use std::ffi::{CStr, c_char, c_void};

type CfRef = *const c_void;
const UTF8: u32 = 0x0800_0100;

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFStringCreateWithCString(allocator: CfRef, text: *const c_char, encoding: u32) -> CfRef;
    fn CFDictionaryGetValue(dictionary: CfRef, key: CfRef) -> CfRef;
    fn CFBooleanGetTypeID() -> usize;
    fn CFGetTypeID(value: CfRef) -> usize;
    fn CFBooleanGetValue(value: CfRef) -> u8;
    fn CFRelease(value: CfRef);
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGSessionCopyCurrentDictionary() -> CfRef;
}

/// Whether the user's session is locked. `None` without a session to ask about.
#[must_use]
pub fn screen_locked() -> Option<bool> {
    const KEY: &CStr = c"CGSSessionScreenIsLocked";
    // SAFETY: takes nothing; the result is null or ours to release.
    let session = unsafe { CGSessionCopyCurrentDictionary() };
    if session.is_null() {
        return None;
    }
    // SAFETY: the text ends with a zero; the result is null or ours to release.
    let key = unsafe { CFStringCreateWithCString(std::ptr::null(), KEY.as_ptr(), UTF8) };
    if key.is_null() {
        // SAFETY: released once.
        unsafe { CFRelease(session) };
        return None;
    }
    // SAFETY: both are valid objects. The value belongs to the dictionary, which
    // is released after the value's last use, and its type is checked first.
    unsafe {
        let value = CFDictionaryGetValue(session, key);
        let locked = !value.is_null()
            && CFGetTypeID(value) == CFBooleanGetTypeID()
            && CFBooleanGetValue(value) != 0;
        CFRelease(key);
        CFRelease(session);
        Some(locked)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn asking_does_not_fail() {
        assert_ne!(super::screen_locked(), Some(true));
    }
}
