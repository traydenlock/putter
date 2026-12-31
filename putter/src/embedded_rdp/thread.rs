//! FreeRDP thread isolation and clipboard file transfer
//!
//! This module provides thread-safe FreeRDP wrapper and clipboard file transfer
//! state management for RDP sessions.
//!
//! # Safety Notes
//!
//! Mutex locks in this module protect simple state flags and process handles.
//! They are held briefly. If a mutex is poisoned (indicating a thread panic while
//! holding the lock), we recover gracefully by extracting the inner value and
//! setting an error state rather than propagating the panic.

use std::collections::HashMap;
use std::collections::VecDeque;
use std::io::Write;
use std::path::PathBuf;

use rustconn_core::rdp_client::ClipboardFileInfo;


// ============================================================================
// Clipboard File Transfer State (for rdp-embedded feature)
// ============================================================================

/// Size of each RANGE request when downloading a clipboard file.
///
/// A clipboard download is pulled in fixed pieces rather than asking for the
/// whole file at once: a single `u32::MAX` request made the server's reply
/// size its own choice, so a large file arrived truncated. 1 MiB keeps the
/// round-trips few while staying well inside what a server will return in one
/// File Contents Response.
pub const FILE_DOWNLOAD_CHUNK_SIZE: u32 = 1024 * 1024;

/// Hard ceiling on the bytes accepted for a single clipboard file.
///
/// Completion is decided from the server's own numbers — its announced size, or
/// a chunk shorter than requested. A server that keeps answering with full
/// chunks past the end of the file therefore satisfies neither condition, and
/// the loop would request forever while `FileDownloadState::data` grew without
/// bound. This is the backstop that does not depend on the peer behaving: the
/// download is abandoned once it exceeds the cap.
///
/// 512 MiB is far above the config files and logs that are the realistic
/// clipboard payload, and low enough that the whole-file RAM buffer cannot
/// exhaust a desktop. Raising it only makes sense together with streaming
/// straight to a temp file — see the note on `FileDownloadState::data`.
pub const MAX_DOWNLOAD_BYTES: u64 = 512 * 1024 * 1024;

/// What [`ClipboardFileTransfer::append_data`] decided after a chunk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChunkOutcome {
    /// The file is fully received and ready to save.
    Complete,
    /// More data is needed; request the next range from this offset.
    NeedMore {
        /// Byte offset the next RANGE request must start at.
        next_offset: u64,
    },
    /// The download passed [`MAX_DOWNLOAD_BYTES`] and was abandoned.
    ///
    /// Treated like a server refusal: the file is dropped and the rest of the
    /// batch continues.
    TooLarge,
    /// No download is tracked under this stream id (already finished, cancelled,
    /// or the chunk belongs to a superseded batch).
    Unknown,
}

#[derive(Debug, Clone)]
pub struct FileDownloadState {
    /// File information from server
    pub file_info: ClipboardFileInfo,
    /// Total file size (may be updated after size request)
    pub total_size: u64,
    /// Bytes received so far
    pub bytes_received: u64,
    /// Accumulated data chunks.
    // ponytail: the whole file is buffered in RAM before it is written, one
    // file at a time and released once saved, so a batch costs at most one
    // file's worth of memory, capped at MAX_DOWNLOAD_BYTES. Fine for the config
    // files and logs that are the realistic clipboard payload; stream straight
    // to a temp file (write each chunk in `append_data`, rename on Complete) if
    // the cap ever needs lifting.
    pub data: Vec<u8>,
    /// Whether download is complete
    pub complete: bool,
    /// Local path where file will be saved
    pub local_path: Option<PathBuf>,
}

impl FileDownloadState {
    /// Creates a new file download state
    pub fn new(file_info: ClipboardFileInfo) -> Self {
        let total_size = file_info.size;
        Self {
            file_info,
            total_size,
            bytes_received: 0,
            data: Vec::new(),
            complete: false,
            local_path: None,
        }
    }

    /// Returns download progress as fraction (0.0 to 1.0)
    pub fn progress(&self) -> f64 {
        if self.total_size == 0 {
            return if self.complete { 1.0 } else { 0.0 };
        }
        crate::utils::progress_fraction(self.bytes_received, self.total_size)
    }
}

/// Manages clipboard file transfer state
#[derive(Debug, Default)]
pub struct ClipboardFileTransfer {
    /// Available files from server clipboard
    pub available_files: Vec<ClipboardFileInfo>,
    /// Active downloads keyed by stream_id
    pub downloads: HashMap<u32, FileDownloadState>,
    /// Next stream ID to use for requests
    pub next_stream_id: u32,
    /// Target directory for saving files
    pub target_directory: Option<PathBuf>,
    /// Total files to download
    pub total_files: usize,
    /// Completed downloads count (bytes fully received, before the disk write)
    pub completed_count: usize,
    /// Files that were received in full but could not be written to disk.
    ///
    /// Separate from `completed_count` because the download succeeding and the
    /// save succeeding are two different things: a full disk or a read-only
    /// target fails the write after every byte has arrived. Without this the
    /// batch reported "Saved N files" even when the write threw the file away.
    pub save_failures: usize,
    /// Files that will never deliver: refused by the server, abandoned for
    /// exceeding [`MAX_DOWNLOAD_BYTES`], or failed before a request went out.
    ///
    /// A refused file is settled but not completed, and [`Self::all_complete`]
    /// asks whether every file is *settled*. Without this counter a single
    /// refusal left `completed_count` permanently short of `total_files`, so the
    /// batch never reported its summary and the button never reset — even when
    /// every other file had saved. That is the common case rather than a rare
    /// one, since a server refuses any directory in the list.
    pub refused_count: usize,
    /// Positions in `available_files` that the batch has yet to start, in order.
    ///
    /// A batch fetches one file at a time. Asking for every file at once kept
    /// all of them in memory together — up to [`MAX_DOWNLOAD_BYTES`] each — and
    /// a large folder copy ran into IronRDP's limit of 1000 pending requests,
    /// so the files past it failed.
    pub pending: VecDeque<usize>,
    /// The "Save N Files" folder picker is open.
    ///
    /// Set from the moment Save is pressed, *before* the picker opens — not
    /// from when a batch starts. Under a portal (Flatpak, Snap) the picker is a
    /// separate Wayland client; returning focus to RustConn makes GTK report a
    /// local clipboard change before the callback with the chosen folder has
    /// even run. Holding from the button press rather than from `begin_batch`
    /// covers that ordering (issue #390).
    pub folder_pick_pending: bool,
    /// A local clipboard change was seen while [`Self::holds_local_announce`]
    /// was true, and still needs to be sent to the server once the hold is
    /// released.
    ///
    /// The change itself is never read or stored here — only that one happened
    /// — because the monitor announces *availability*, not data; the server
    /// pulls the actual text later with its own Format Data Request.
    pub announce_deferred: bool,
}

impl ClipboardFileTransfer {
    /// Creates a new file transfer manager
    pub fn new() -> Self {
        Self {
            available_files: Vec::new(),
            downloads: HashMap::new(),
            next_stream_id: 1,
            target_directory: None,
            total_files: 0,
            completed_count: 0,
            save_failures: 0,
            refused_count: 0,
            pending: VecDeque::new(),
            folder_pick_pending: false,
            announce_deferred: false,
        }
    }

    /// Sets available files from server clipboard
    ///
    /// Does **not** reset `next_stream_id`: ids stay monotonic for the lifetime
    /// of the widget. Restarting them at 1 for each list meant a late reply from
    /// a superseded batch matched a fresh download holding the same id, and its
    /// bytes were appended to the wrong file with nothing to detect it. A
    /// never-reused id makes that stale reply land on no download at all, which
    /// [`Self::append_data`] already reports as [`ChunkOutcome::Unknown`].
    pub fn set_available_files(&mut self, files: Vec<ClipboardFileInfo>) {
        self.available_files = files;
        self.downloads.clear();
        self.reset_batch_counters();
        // The remote just announced a clipboard of its own — a newer one than
        // whatever a local change deferred earlier was waiting to replace.
        // Sending that stale change once some later, unrelated hold came down
        // would override the list just received (issue #390, review finding:
        // deferral outliving a superseded batch).
        self.announce_deferred = false;
    }

    /// Withdraws the offer: the remote clipboard no longer holds these files.
    ///
    /// The list is dropped, so a folder picked after this saves nothing. A file
    /// already in flight is left to finish, but nothing new is asked for: the
    /// server answers a request from whatever its clipboard holds now, so a
    /// later request could return another file's bytes under this name. The
    /// files the batch had not started are settled as not delivered, so the
    /// summary still comes.
    pub fn withdraw_offer(&mut self) {
        self.available_files.clear();
        self.refused_count += self.pending.len();
        self.pending.clear();
        // Same reasoning as `set_available_files`: the remote clipboard just
        // changed to something that is not files, so a local change deferred
        // earlier must not be sent on top of it later (issue #390).
        self.announce_deferred = false;
    }

    /// Arms a fresh "Save N Files" run over the list offered right now.
    ///
    /// Returns how many files the run will fetch, zero when the offer was
    /// withdrawn while the folder dialog was open. The list is read here, when
    /// the folder has been picked, rather than when the button was pressed: a
    /// snapshot taken at the press counted files that a list arriving in
    /// between did not have, so the batch could never settle.
    ///
    /// Every counter is zeroed here rather than only in
    /// [`Self::set_available_files`], because a second click on the *same* list
    /// never re-announces it: the previous run's `save_failures` would then be
    /// added to the new summary, and its finished downloads would still be in
    /// the map. Takes the target directory so a run cannot be armed without one.
    pub fn begin_batch(&mut self, target_directory: PathBuf) -> usize {
        self.downloads.clear();
        self.reset_batch_counters();
        // The folder has been picked, so the hold the button press armed via
        // `begin_folder_pick` is no longer needed on its own account: from here
        // `holds_local_announce` is carried by the batch itself (`total_files`
        // below) until every file settles.
        self.folder_pick_pending = false;
        self.target_directory = Some(target_directory);
        self.total_files = self.available_files.len();
        self.pending = (0..self.total_files).collect();
        self.total_files
    }

    /// Starts the batch's next file: its stream id and the server's index for
    /// the size request, or `None` once every file has been started.
    ///
    /// A position the list no longer holds is settled as not delivered rather
    /// than skipped, or the batch would wait for it forever.
    pub fn start_next_download(&mut self) -> Option<(u32, u32)> {
        while let Some(position) = self.pending.pop_front() {
            let started = u32::try_from(position)
                .ok()
                .and_then(|position| self.start_download(position));
            if let Some(stream_id) = started
                && let Some(file_index) = self.file_index_of(stream_id)
            {
                return Some((stream_id, file_index));
            }
            self.refused_count += 1;
        }
        None
    }

    /// Zeroes the per-run tallies and queue, leaving the file list and the
    /// stream-id sequence.
    fn reset_batch_counters(&mut self) {
        self.total_files = 0;
        self.completed_count = 0;
        self.save_failures = 0;
        self.refused_count = 0;
        self.pending.clear();
    }

    /// Starts download for a file, returns stream_id
    pub fn start_download(&mut self, file_index: u32) -> Option<u32> {
        let file_info = self.available_files.get(file_index as usize)?.clone();
        let stream_id = self.next_stream_id;
        // Saturating rather than wrapping: at the ceiling ids would start
        // colliding with live downloads, which is the very thing monotonic ids
        // exist to prevent. Reaching it needs 4 billion downloads in one
        // session, so stalling the sequence is the safer end state.
        self.next_stream_id = self.next_stream_id.saturating_add(1);
        self.downloads
            .insert(stream_id, FileDownloadState::new(file_info));
        Some(stream_id)
    }

    /// Updates file size for a download
    pub fn update_size(&mut self, stream_id: u32, size: u64) {
        if let Some(state) = self.downloads.get_mut(&stream_id) {
            state.total_size = size;
        }
    }

    /// Drops a download whose size reply is over [`MAX_DOWNLOAD_BYTES`].
    ///
    /// Returns whether it was dropped. Such a file is settled as not delivered
    /// before any of it is fetched, instead of being pulled up to the cap only
    /// to be thrown away there.
    pub fn refuse_if_oversized(&mut self, stream_id: u32, size: u64) -> bool {
        if size <= MAX_DOWNLOAD_BYTES || self.downloads.remove(&stream_id).is_none() {
            return false;
        }
        self.refused_count += 1;
        true
    }

    /// Drops a download the server refused, so the batch is not left waiting on
    /// a stream that will never deliver data. Returns whether one was removed.
    ///
    /// Counts the file as settled-but-not-delivered so [`Self::all_complete`]
    /// can still become true for the batch. A refusal for a stream that is not
    /// tracked — a duplicate error, or one for a superseded batch — is ignored
    /// rather than counted, otherwise it would settle a file that is still in
    /// flight.
    pub fn cancel_download(&mut self, stream_id: u32) -> bool {
        let removed = self.downloads.remove(&stream_id);
        if let Some(state) = removed {
            // A download already counted as complete must not be counted again
            // under a different tally, or the batch would over-settle.
            if !state.complete {
                self.refused_count += 1;
            }
            return true;
        }
        false
    }

    /// The announced file index for an active download, for building the next
    /// RANGE request on the same file.
    pub fn file_index_of(&self, stream_id: u32) -> Option<u32> {
        self.downloads.get(&stream_id).map(|d| d.file_info.index)
    }

    /// Appends a received data chunk and reports what to do next.
    ///
    /// The server delivers a file in one or more chunks, so completion is decided
    /// by comparing bytes received against the known size — not by trusting a
    /// per-chunk "last" flag (there is no reliable one on the wire). A short chunk
    /// (fewer bytes than asked) also means end of file: a server that has no more
    /// to give returns less rather than signalling separately.
    pub fn append_data(&mut self, stream_id: u32, data: &[u8], short_chunk: bool) -> ChunkOutcome {
        let Some(state) = self.downloads.get_mut(&stream_id) else {
            return ChunkOutcome::Unknown;
        };

        // A download that already finished keeps its state in the map until the
        // save step has read it, so a duplicate or late chunk can still arrive
        // here. Appending it would corrupt the buffer, and counting it again
        // would push `completed_count` past `total_files` — settling the batch
        // while other files are still in flight and re-writing this one.
        if state.complete {
            return ChunkOutcome::Unknown;
        }

        state.data.extend_from_slice(data);
        state.bytes_received += data.len() as u64;

        // Neither completion condition below depends on us rather than the peer,
        // so check the one that does first. See `MAX_DOWNLOAD_BYTES`.
        if state.bytes_received > MAX_DOWNLOAD_BYTES {
            // Drop the buffer now rather than at removal: the point of the cap
            // is to stop holding these bytes.
            state.data = Vec::new();
            self.downloads.remove(&stream_id);
            self.refused_count += 1;
            return ChunkOutcome::TooLarge;
        }

        // total_size 0 means the size request has not landed yet; treat any
        // short chunk as the end, otherwise wait for the byte count to catch up.
        let done =
            short_chunk || (state.total_size > 0 && state.bytes_received >= state.total_size);
        if done {
            state.complete = true;
            self.completed_count += 1;
            ChunkOutcome::Complete
        } else {
            ChunkOutcome::NeedMore {
                next_offset: state.bytes_received,
            }
        }
    }

    /// Records that a fully received file could not be written to disk.
    ///
    /// The bytes arrived, so `completed_count` already counted it; this notes
    /// that the save step failed so the batch summary can say "saved N, M
    /// failed" instead of a bare "Saved N files".
    pub const fn record_save_failure(&mut self) {
        self.save_failures += 1;
    }

    /// Number of files that downloaded in full but could not be saved.
    pub const fn save_failures(&self) -> usize {
        self.save_failures
    }

    /// Files actually written to disk: everything that completed, minus the
    /// ones whose disk write failed.
    pub const fn saved_count(&self) -> usize {
        self.completed_count.saturating_sub(self.save_failures)
    }

    /// Files the server never delivered, for the batch summary.
    pub const fn refused_count(&self) -> usize {
        self.refused_count
    }

    /// Files whose fate is decided: delivered, or known never to arrive.
    const fn settled_count(&self) -> usize {
        self.completed_count + self.refused_count
    }

    /// Saves a completed download to disk and releases its buffer.
    ///
    /// The name comes from the server, so it is reduced to a single safe
    /// component first and the write refuses to clobber an existing file — see
    /// [`sanitized_file_name`] and [`create_new_in`].
    ///
    /// # Errors
    /// Returns [`std::io::ErrorKind::NotFound`] if no download is tracked under
    /// `stream_id` or no target directory is set, [`std::io::ErrorKind::InvalidData`]
    /// if the download has not finished, [`std::io::ErrorKind::InvalidInput`] if
    /// the server's filename cannot be made safe, and any underlying I/O error
    /// from creating or writing the file.
    pub fn save_download(&mut self, stream_id: u32) -> Result<PathBuf, std::io::Error> {
        let not_found = || std::io::Error::new(std::io::ErrorKind::NotFound, "Download not found");
        let complete = self
            .downloads
            .get(&stream_id)
            .map(|state| state.complete)
            .ok_or_else(not_found)?;
        if !complete {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "Download not complete",
            ));
        }
        // A finished download is written once and then released, whether the
        // write succeeds or not. Its bytes used to stay in memory until the next
        // batch, so every saved file stayed resident for the rest of the session.
        // A late chunk for it now finds no download, which `append_data` already
        // reports as `Unknown`.
        let state = self.downloads.remove(&stream_id).ok_or_else(not_found)?;

        let target_dir = self.target_directory.as_ref().ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::NotFound, "Target directory not set")
        })?;

        let name = sanitized_file_name(&state.file_info.name).ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "server sent a filename that cannot be written safely",
            )
        })?;

        let (file_path, mut file) = create_new_in(target_dir, &name)?;
        file.write_all(&state.data)?;
        Ok(file_path)
    }

    /// Returns overall progress (0.0 to 1.0)
    ///
    /// Counts settled files, not completed ones, so a batch containing a file
    /// the server refused still reaches 1.0 instead of stalling just short of it.
    pub fn overall_progress(&self) -> f64 {
        if self.total_files == 0 {
            return 0.0;
        }
        crate::utils::progress_fraction(self.settled_count() as u64, self.total_files as u64)
    }

    /// Returns true once every file in the batch is settled.
    ///
    /// Settled means delivered *or* known never to arrive. Asking only about
    /// completed files meant one refusal held the batch open forever, so the
    /// summary and the completion callback never came.
    pub const fn all_complete(&self) -> bool {
        self.total_files > 0 && self.settled_count() >= self.total_files
    }

    /// Marks that the "Save N Files" folder picker is about to open.
    ///
    /// Called before `dialog.select_folder(...)`, not from its callback: focus
    /// can return to RustConn — and with it a spurious local clipboard
    /// `changed` signal — before the callback carrying the chosen path has run.
    /// The hold has to be in place for that window too (issue #390).
    pub const fn begin_folder_pick(&mut self) {
        self.folder_pick_pending = true;
    }

    /// Releases the hold [`Self::begin_folder_pick`] took, without a batch
    /// having started: the dialog was dismissed, cancelled, failed, or
    /// returned no path, or the remote clipboard no longer offered anything by
    /// the time a batch would have started.
    pub const fn cancel_folder_pick(&mut self) {
        self.folder_pick_pending = false;
    }

    /// Whether a local clipboard change must not be announced to the server
    /// right now.
    ///
    /// True while the folder picker is open, and while a batch has files that
    /// have not yet settled: announcing in either window replaces the
    /// server-side clipboard the in-flight download is reading from (MS-RDPECLIP
    /// Format List PDUs are not additive — each one replaces the last), so the
    /// server stops answering `FileContentsRequest`s for a file RustConn is
    /// still fetching and the transfer times out with nothing saved
    /// (issue #390).
    pub const fn holds_local_announce(&self) -> bool {
        self.folder_pick_pending || (self.total_files > 0 && !self.all_complete())
    }

    /// Records that a local clipboard change happened while
    /// [`Self::holds_local_announce`] was true, so it can be sent once the hold
    /// is released instead of being lost.
    pub const fn defer_announce(&mut self) {
        self.announce_deferred = true;
    }

    /// Takes and clears the deferred-announce flag, so it fires at most once
    /// per change it was set for.
    pub fn take_deferred_announce(&mut self) -> bool {
        std::mem::take(&mut self.announce_deferred)
    }

    /// Discards a deferred announce without sending it.
    ///
    /// Used when the remote clipboard itself changes to something new while an
    /// announce was deferred: the remote's own Format List PDU just became the
    /// shared clipboard's current content, and sending the stale local change
    /// afterwards would replace it — the same clobbering
    /// [`Self::holds_local_announce`] exists to prevent, just arriving from the
    /// other direction (issue #390, review finding: deferral outliving a
    /// superseded batch).
    pub const fn drop_deferred_announce(&mut self) {
        self.announce_deferred = false;
    }

    /// Clears all state
    pub fn clear(&mut self) {
        self.available_files.clear();
        self.downloads.clear();
        self.next_stream_id = 1;
        self.target_directory = None;
        self.reset_batch_counters();
        self.folder_pick_pending = false;
        self.announce_deferred = false;
    }
}

/// Reduces a server-supplied clipboard filename to one safe path component.
///
/// `cFileName` in the file descriptor is whatever the peer chose to send, and
/// `Path::join` *replaces* its base when handed an absolute path — so an
/// unchecked name let a malicious or compromised RDP server write anywhere the
/// user could, the moment a target folder was picked. `..` traversed out of the
/// folder for the same reason.
///
/// Only the final component survives, split on both separators because a
/// Windows server sends Windows paths for a file inside a copied folder (a
/// nested path is flattened to its filename rather than recreating the tree —
/// this code does not walk a directory hierarchy). Returns `None` for anything
/// with no usable component left: empty, whitespace, `.`, `..`, or a name
/// carrying an interior NUL.
///
/// Leading dots are stripped as well, the way a browser treats a download. The
/// name is the server's and the user never sees it — the button shows only a
/// count — so `.bash_profile` or `.zshenv` would land in the chosen folder as a
/// hidden file that the next login shell runs; `create_new` only refuses to
/// *overwrite* one that exists. Control and bidirectional-override characters
/// are dropped too, since they change what a file manager shows without being
/// visible themselves: `"\u{202E}fdp.exe"` reads as `exe.pdf`.
fn sanitized_file_name(raw: &str) -> Option<String> {
    let last = raw.rsplit(['/', '\\']).next()?;
    if last.contains('\0') {
        return None;
    }
    let visible: String = last.chars().filter(|&c| !is_hidden_name_char(c)).collect();
    // Dots and whitespace together, so `. .profile` cannot leave a dot behind.
    let name = visible
        .trim_start_matches(|c: char| c == '.' || c.is_whitespace())
        .trim_end();
    if name.is_empty() {
        return None;
    }
    Some(name.to_string())
}

/// Whether `c` changes how a filename displays without being visible in it: the
/// C0 and C1 controls, DEL, and the Unicode bidirectional formatting characters.
fn is_hidden_name_char(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
        )
}

/// Creates `name` inside `dir` without ever overwriting an existing file.
///
/// Uses `create_new`, so the check and the create are one atomic step — testing
/// with `exists()` first would leave a window in which the file appears. On a
/// collision the stem gains a ` (1)`, ` (2)` … suffix, the convention a browser
/// download uses. Two descriptors in one batch can legitimately carry the same
/// name, and silently truncating the first file was the old behaviour.
///
/// # Errors
/// Any I/O error other than a collision, and
/// [`std::io::ErrorKind::AlreadyExists`] once the suffix budget is exhausted.
fn create_new_in(
    dir: &std::path::Path,
    name: &str,
) -> Result<(PathBuf, std::fs::File), std::io::Error> {
    /// Enough suffixes to cover any realistic clipboard batch while still
    /// terminating if something is generating names in a loop.
    const MAX_ATTEMPTS: u32 = 999;

    let mut attempt = 0u32;
    loop {
        let candidate = dir.join(if attempt == 0 {
            name.to_string()
        } else {
            suffixed_name(name, attempt)
        });
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(file) => return Ok((candidate, file)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && attempt < MAX_ATTEMPTS => {
                attempt += 1;
            }
            Err(e) => return Err(e),
        }
    }
}

/// Inserts ` (n)` before the extension: `notes.txt` → `notes (1).txt`.
///
/// A name with no extension, or a dotfile like `.bashrc` (all stem, no
/// extension as far as `Path` is concerned), gets the suffix appended.
fn suffixed_name(name: &str, n: u32) -> String {
    let path = std::path::Path::new(name);
    match (path.file_stem(), path.extension()) {
        (Some(stem), Some(ext)) => {
            format!("{} ({n}).{}", stem.to_string_lossy(), ext.to_string_lossy())
        }
        _ => format!("{name} ({n})"),
    }
}

// ============================================================================
// Mutex Poisoning Recovery Helpers
// ============================================================================
