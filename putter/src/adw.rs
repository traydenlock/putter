//! The dialog and tab types that RustConn's session logic builds. The dialogs
//! are plain descriptions here; `ui` draws them.
use std::cell::{Cell, RefCell};
use std::rc::Rc;

pub mod prelude {}
pub use crate::gtk4::ApplicationWindow;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResponseAppearance {
    Default,
    Suggested,
    Destructive,
}

/// One text field of an alert dialog.
#[derive(Clone, Default)]
pub struct EntryRow {
    pub title: Rc<RefCell<String>>,
    pub secret: bool,
    pub value: Rc<RefCell<zeroize::Zeroizing<String>>>,
    submits: Rc<Cell<bool>>,
    /// The dialog opens with the keyboard in this field.
    pub starts: Rc<Cell<bool>>,
    /// Not empty for a row that picks from a list.
    pub options: Rc<Vec<String>>,
    pub picked: Rc<Cell<usize>>,
}
pub type PasswordEntryRow = EntryRow;
pub struct EntryRowBuilder(EntryRow);
impl EntryRow {
    pub fn entry(title: impl Into<String>, secret: bool) -> Self {
        Self { title: Rc::new(RefCell::new(title.into())), secret, ..Self::default() }
    }
    pub fn choice(title: impl Into<String>, options: Vec<String>) -> Self {
        Self {
            title: Rc::new(RefCell::new(title.into())),
            options: Rc::new(options),
            ..Self::default()
        }
    }
    /// The typed text or the chosen option.
    pub fn answer(&self) -> String {
        self.options.get(self.picked.get()).cloned().unwrap_or_else(|| self.text())
    }
    /// A password field.
    pub fn builder() -> EntryRowBuilder {
        EntryRowBuilder(Self { secret: true, ..Self::default() })
    }
    pub fn text(&self) -> String {
        self.value.borrow().to_string()
    }
    pub fn set_text(&self, s: &str) {
        *self.value.borrow_mut() = zeroize::Zeroizing::new(s.to_string());
    }
    pub fn downgrade(&self) -> crate::glib::WeakRef<Self> {
        crate::glib::WeakRef(self.clone())
    }
}
impl EntryRowBuilder {
    pub fn title(self, t: impl Into<String>) -> Self {
        *self.0.title.borrow_mut() = t.into();
        self
    }
    pub fn activates_default(self, on: bool) -> Self {
        self.0.submits.set(on);
        self
    }
    pub fn build(self) -> EntryRow {
        self.0
    }
}

/// What an alert dialog shows below its text.
#[derive(Clone, Default)]
pub struct PreferencesGroup {
    pub rows: Rc<RefCell<Vec<EntryRow>>>,
}
impl PreferencesGroup {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn add(&self, row: &EntryRow) {
        self.rows.borrow_mut().push(row.clone());
    }
}

type OnResponse = Rc<dyn Fn(&AlertDialog, &str)>;

#[derive(Default)]
pub struct AlertInner {
    pub heading: String,
    pub body: RefCell<String>,
    pub responses: RefCell<Vec<(String, String, Option<ResponseAppearance>)>>,
    pub default: RefCell<Option<String>>,
    pub close: RefCell<String>,
    pub fields: RefCell<Option<PreferencesGroup>>,
    /// Read-only text shown in a scrolling monospace box.
    pub preview: RefCell<Option<String>>,
    pub check: RefCell<Option<(String, Rc<Cell<bool>>)>>,
    on_response: RefCell<Vec<OnResponse>>,
    done: Cell<bool>,
    /// A line below the fields; true marks an error.
    pub status: RefCell<Option<(String, bool)>>,
    /// Buttons are off while a check runs.
    pub busy: Cell<bool>,
    /// This response needs text in the first field.
    pub needs_text: RefCell<Option<String>>,
    /// Runs instead of closing when this response is chosen. The check ends
    /// with `accept` or `reject`.
    check_first: RefCell<Option<(String, Rc<dyn Fn(&AlertDialog)>)>>,
    pub markup_links: Cell<bool>,
}

#[derive(Clone, Default)]
pub struct AlertDialog(pub Rc<AlertInner>);
impl AlertDialog {
    pub fn new(heading: Option<&str>, body: Option<&str>) -> Self {
        Self(Rc::new(AlertInner {
            heading: heading.unwrap_or_default().to_string(),
            body: RefCell::new(body.unwrap_or_default().to_string()),
            close: RefCell::new("close".into()),
            ..AlertInner::default()
        }))
    }
    pub fn add_response(&self, id: &str, label: &str) {
        self.0.responses.borrow_mut().push((id.into(), label.into(), None));
    }
    pub fn add_responses(&self, all: &[(&str, &str)]) {
        for (id, label) in all {
            self.add_response(id, label);
        }
    }
    pub fn set_response_appearance(&self, id: &str, a: ResponseAppearance) {
        for r in self.0.responses.borrow_mut().iter_mut().filter(|r| r.0 == id) {
            r.2 = Some(a);
        }
    }
    pub fn set_default_response(&self, id: Option<&str>) {
        *self.0.default.borrow_mut() = id.map(str::to_string);
    }
    pub fn set_close_response(&self, id: &str) {
        *self.0.close.borrow_mut() = id.to_string();
    }
    pub fn set_body(&self, body: &str) {
        *self.0.body.borrow_mut() = body.to_string();
    }
    pub fn set_extra_child(&self, group: Option<&PreferencesGroup>) {
        *self.0.fields.borrow_mut() = group.cloned();
    }
    pub fn set_preview(&self, text: String) {
        *self.0.preview.borrow_mut() = Some(text);
    }
    pub fn set_check(&self, label: String, on: bool) -> Rc<Cell<bool>> {
        let c = Rc::new(Cell::new(on));
        *self.0.check.borrow_mut() = Some((label, c.clone()));
        c
    }
    /// `detail` limits the callback to one response.
    pub fn connect_response(&self, detail: Option<&str>, f: impl Fn(&Self, &str) + 'static) {
        let detail = detail.map(str::to_string);
        self.0.on_response.borrow_mut().push(Rc::new(move |d, r| {
            if detail.as_deref().is_none_or(|want| want == r) {
                f(d, r);
            }
        }));
    }
    pub fn check_first(&self, id: &str, f: impl Fn(&Self) + 'static) {
        *self.0.needs_text.borrow_mut() = Some(id.to_string());
        *self.0.check_first.borrow_mut() = Some((id.to_string(), Rc::new(f)));
    }
    /// Shows a line while the check runs.
    pub fn wait(&self, text: String) {
        *self.0.status.borrow_mut() = Some((text, false));
        self.0.busy.set(true);
        crate::ui::refresh();
    }
    pub fn reject(&self, text: String) {
        *self.0.status.borrow_mut() = Some((text, true));
        self.0.busy.set(false);
        crate::ui::refresh();
    }
    pub fn first_text(&self) -> String {
        let f = self.0.fields.borrow();
        f.as_ref().and_then(|g| g.rows.borrow().first().map(EntryRow::text)).unwrap_or_default()
    }
    pub fn is_enabled(&self, id: &str) -> bool {
        !self.0.busy.get()
            && (self.0.needs_text.borrow().as_deref() != Some(id) || !self.first_text().is_empty())
    }
    pub fn is_done(&self) -> bool {
        self.0.done.get()
    }
    /// What a press of a button does: the check if the response has one.
    pub fn press(&self, id: &str) {
        if !self.is_enabled(id) {
            return;
        }
        let check = self.0.check_first.borrow().clone();
        match check {
            Some((want, f)) if want == id => f(self),
            _ => self.respond(id),
        }
    }
    /// Answers the dialog. Only the first answer counts.
    pub fn respond(&self, id: &str) {
        if self.0.done.replace(true) {
            return;
        }
        crate::ui::refresh();
        let hooks: Vec<OnResponse> = self.0.on_response.borrow_mut().drain(..).collect();
        for h in hooks {
            h(self, id);
        }
    }
    pub fn present<W>(&self, _: Option<W>) {
        let d = self.clone();
        crate::ui::post(move |view, window, cx| view.push_alert(d, window, cx));
    }
}

#[derive(Default, Debug)]
pub struct PageInner {
    title: RefCell<String>,
    tooltip: RefCell<String>,
    icon: RefCell<String>,
    loading: Cell<bool>,
    attention: Cell<bool>,
    pinned: Cell<bool>,
    pub selected: Cell<bool>,
    pub notice: RefCell<Option<(String, String)>>,
}

/// Title, icon and state marks of a session, as its tab shows them.
#[derive(Clone, Default, Debug)]
pub struct TabPage(pub Rc<PageInner>);
impl PartialEq for TabPage {
    fn eq(&self, o: &Self) -> bool {
        Rc::ptr_eq(&self.0, &o.0)
    }
}
impl TabPage {
    pub fn new(title: &str, icon: &str) -> Self {
        let p = Self::default();
        p.set_title(title);
        p.set_tooltip(title);
        p.set_icon(icon);
        p
    }
    pub fn title(&self) -> String {
        self.0.title.borrow().clone()
    }
    pub fn set_title(&self, t: &str) {
        *self.0.title.borrow_mut() = t.to_string();
        crate::ui::refresh();
    }
    pub fn tooltip(&self) -> String {
        self.0.tooltip.borrow().clone()
    }
    pub fn set_tooltip(&self, t: &str) {
        *self.0.tooltip.borrow_mut() = t.to_string();
    }
    pub fn icon(&self) -> String {
        self.0.icon.borrow().clone()
    }
    pub fn set_icon(&self, t: &str) {
        *self.0.icon.borrow_mut() = t.to_string();
        crate::ui::refresh();
    }
    pub fn is_loading(&self) -> bool {
        self.0.loading.get()
    }
    pub fn set_loading(&self, on: bool) {
        self.0.loading.set(on);
        crate::ui::refresh();
    }
    pub fn needs_attention(&self) -> bool {
        self.0.attention.get()
    }
    pub fn set_needs_attention(&self, on: bool) {
        self.0.attention.set(on);
    }
    pub fn is_pinned(&self) -> bool {
        self.0.pinned.get()
    }
    pub fn set_pinned(&self, on: bool) {
        self.0.pinned.set(on);
        crate::ui::refresh();
    }
    pub fn is_selected(&self) -> bool {
        self.0.selected.get()
    }
}

/// A bar above the sessions with one message and at most one button.
#[derive(Default)]
pub struct Banner {
    pub title: RefCell<String>,
    pub button: RefCell<Option<String>>,
    /// Action of the button; without one it only hides the banner.
    pub action: RefCell<Option<String>>,
    pub revealed: Cell<bool>,
}
impl Banner {
    pub fn show(&self, title: String, button: String, action: Option<&str>) {
        *self.title.borrow_mut() = title;
        *self.button.borrow_mut() = Some(button);
        *self.action.borrow_mut() = action.map(str::to_string);
        self.set_revealed(true);
    }
    pub fn set_revealed(&self, on: bool) {
        self.revealed.set(on);
        crate::ui::refresh();
    }
}
