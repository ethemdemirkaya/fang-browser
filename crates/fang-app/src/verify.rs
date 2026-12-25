//! Asks Windows whether the person at the computer is the one who is signed in: with Windows
//! Hello, or with the password of Windows if Hello is not set up.
//!
//! This is a question, not a lock: the vault can be opened without it by every program of the
//! same user, see docs/GUVENLIK.md. It keeps somebody who only sits down at the computer from
//! reading or copying passwords.

use windows_sys::Win32::Foundation::HWND;

#[cfg(test)]
thread_local! {
    /// What the person answers in tests, and how often they were asked. No test may show a
    /// window of Windows.
    pub static ANSWER: std::cell::Cell<(bool, u32)> = const { std::cell::Cell::new((false, 0)) };
}

/// A window handle that may go to another thread.
#[derive(Clone, Copy)]
pub struct Owner(#[cfg_attr(test, expect(dead_code))] pub HWND);

// SAFETY: the handle is only a number, which Windows takes from every thread.
unsafe impl Send for Owner {}

/// Shows the dialog, and calls `done` with the answer from another thread. Everything that goes
/// wrong counts as "no".
#[cfg(not(test))]
pub fn ask(owner: Owner, message: &'static str, done: impl FnOnce(bool) + Send + 'static) {
    std::thread::spawn(move || {
        let owner = owner;
        done(real::ask(owner.0, message));
    });
}

#[cfg(test)]
pub fn ask(_: Owner, _: &'static str, done: impl FnOnce(bool) + Send + 'static) {
    let (answer, asked) = ANSWER.get();
    ANSWER.set((answer, asked + 1));
    done(answer);
}

/// Only `available` runs in tests, because it shows nothing.
#[cfg_attr(test, allow(dead_code))]
mod real {
    use std::ffi::c_void;
    use std::ptr::{null, null_mut};
    use std::time::Duration;
    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_ACCOUNT_RESTRICTION, GetLastError, HANDLE, HWND,
    };
    use windows_sys::Win32::Security::Credentials::{
        CRED_PACK_PROTECTED_CREDENTIALS, CREDUI_INFOW, CREDUIWIN_ENUMERATE_CURRENT_USER,
        CredUIPromptForWindowsCredentialsW, CredUnPackAuthenticationBufferW,
    };
    use windows_sys::Win32::Security::{
        CopySid, GetTokenInformation, LOGON32_LOGON_INTERACTIVE, LOGON32_PROVIDER_DEFAULT,
        LogonUserW, LookupAccountNameW, TOKEN_QUERY, TOKEN_USER, TokenUser,
    };
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    use windows_sys::core::{GUID, HRESULT};
    use zeroize::{Zeroize, Zeroizing};

    type Text = *mut c_void;

    // Missing in `windows-sys`.
    #[link(name = "combase", kind = "raw-dylib")]
    unsafe extern "system" {
        fn RoInitialize(kind: i32) -> HRESULT;
        fn RoUninitialize();
        fn RoGetActivationFactory(class: Text, id: *const GUID, factory: *mut Object) -> HRESULT;
        fn WindowsCreateString(text: *const u16, length: u32, made: *mut Text) -> HRESULT;
        fn WindowsDeleteString(text: Text) -> HRESULT;
    }

    const MANY_THREADS: i32 = 1;
    const CLASS: &str = "Windows.Security.Credentials.UI.UserConsentVerifier";
    const STATICS: GUID = GUID::from_u128(0xaf4f3f91_564c_4ddc_b8b5_973447627c65);
    const FOR_WINDOW: GUID = GUID::from_u128(0x39e050c3_4e74_441a_8dc0_b81104df949c);
    const ASYNC_INFO: GUID = GUID::from_u128(0x00000036_0000_0000_c000_000000000046);
    /// `IAsyncOperation<UserConsentVerificationResult>`
    const RESULT: GUID = GUID::from_u128(0xfd596ffd_2318_558f_9dbe_d21df43764a5);

    /// Values of `AsyncStatus`.
    const STARTED: i32 = 0;
    const COMPLETED: i32 = 1;
    /// Values of `UserConsentVerificationResult` and, except the last one, of
    /// `UserConsentVerifierAvailability`.
    const YES: i32 = 0;
    const NO_DEVICE: i32 = 1;
    const NOT_SET_UP: i32 = 2;

    /// A COM object, which is released when dropped.
    #[repr(transparent)]
    struct Object(*mut c_void);

    impl Object {
        /// The function at this place of the table of the object.
        ///
        /// # Safety
        /// `F` has to be the type of that function.
        unsafe fn method<F: Copy>(&self, index: usize) -> F {
            const { assert!(size_of::<F>() == size_of::<*const c_void>()) };
            // SAFETY: an object starts with a pointer to its table of functions.
            unsafe {
                let table = *self.0.cast::<*const *const c_void>();
                std::mem::transmute_copy(&*table.add(index))
            }
        }

        fn cast(&self, id: &GUID) -> Option<Self> {
            type Query = unsafe extern "system" fn(Text, *const GUID, *mut Object) -> HRESULT;
            let mut found = Self(null_mut());
            // SAFETY: the first function of every object is `QueryInterface`.
            let result = unsafe { self.method::<Query>(0)(self.0, id, &mut found) };
            (result >= 0 && !found.0.is_null()).then_some(found)
        }

        /// Calls a function that writes one number.
        ///
        /// # Safety
        /// The function at `index` has to be one.
        unsafe fn number(&self, index: usize) -> Option<i32> {
            type Get = unsafe extern "system" fn(Text, *mut i32) -> HRESULT;
            let mut value = 0;
            // SAFETY: the caller knows the function.
            let result = unsafe { self.method::<Get>(index)(self.0, &mut value) };
            (result >= 0).then_some(value)
        }

        /// Waits for the answer of an asynchronous operation with a number as its result. The
        /// person can take as long as they want.
        fn wait(&self) -> Option<i32> {
            let info = self.cast(&ASYNC_INFO)?;
            loop {
                // SAFETY: function 7 of `IAsyncInfo` gives the state.
                match unsafe { info.number(7) }? {
                    STARTED => std::thread::sleep(Duration::from_millis(50)),
                    // SAFETY: function 8 of `IAsyncOperation` gives the result.
                    COMPLETED => return unsafe { self.number(8) },
                    _ => return None,
                }
            }
        }
    }

    impl Drop for Object {
        fn drop(&mut self) {
            type Release = unsafe extern "system" fn(Text) -> u32;
            if !self.0.is_null() {
                // SAFETY: the third function of every object is `Release`, and this is the only
                // place that calls it.
                unsafe { self.method::<Release>(2)(self.0) };
            }
        }
    }

    struct WinText(Text);

    impl WinText {
        fn new(text: &str) -> Option<Self> {
            let wide: Vec<u16> = text.encode_utf16().collect();
            let mut made = null_mut();
            // SAFETY: the text is copied.
            let result =
                unsafe { WindowsCreateString(wide.as_ptr(), wide.len() as u32, &mut made) };
            (result >= 0).then_some(Self(made))
        }
    }

    impl Drop for WinText {
        fn drop(&mut self) {
            // SAFETY: it was made in `new`.
            unsafe { WindowsDeleteString(self.0) };
        }
    }

    /// Runs something with the Windows Runtime on this thread.
    fn with_runtime<T>(run: impl FnOnce() -> Option<T>) -> Option<T> {
        // SAFETY: every successful call is ended by the other one, after all objects are gone.
        unsafe {
            if RoInitialize(MANY_THREADS) < 0 {
                return None;
            }
            let answer = run();
            RoUninitialize();
            answer
        }
    }

    fn factory(id: &GUID) -> Option<Object> {
        let class = WinText::new(CLASS)?;
        let mut factory = Object(null_mut());
        // SAFETY: the name and the id live as long as the call.
        let result = unsafe { RoGetActivationFactory(class.0, id, &mut factory) };
        (result >= 0 && !factory.0.is_null()).then_some(factory)
    }

    /// Whether Windows Hello can be used, as a number of `UserConsentVerifierAvailability`.
    /// Shows nothing.
    pub fn available() -> Option<i32> {
        type Check = unsafe extern "system" fn(Text, *mut Object) -> HRESULT;
        with_runtime(|| {
            let statics = factory(&STATICS)?;
            let mut operation = Object(null_mut());
            // SAFETY: function 6 of this interface is `CheckAvailabilityAsync`.
            let result = unsafe { statics.method::<Check>(6)(statics.0, &mut operation) };
            (result >= 0 && !operation.0.is_null()).then(|| operation.wait())?
        })
    }

    fn hello(owner: HWND, message: &str) -> Option<i32> {
        type Request =
            unsafe extern "system" fn(Text, HWND, Text, *const GUID, *mut Object) -> HRESULT;
        with_runtime(|| {
            let factory = factory(&FOR_WINDOW)?;
            let message = WinText::new(message)?;
            let mut operation = Object(null_mut());
            // SAFETY: function 6 of this interface is `RequestVerificationForWindowAsync`.
            let result = unsafe {
                let request = factory.method::<Request>(6);
                request(factory.0, owner, message.0, &RESULT, &mut operation)
            };
            (result >= 0 && !operation.0.is_null()).then(|| operation.wait())?
        })
    }

    pub fn ask(owner: HWND, message: &str) -> bool {
        let ready = available();
        let answer = match ready {
            Some(YES) => hello(owner, message),
            other => other.filter(|other| *other != YES),
        };
        match answer {
            Some(YES) => ready == Some(YES),
            // Only without Hello. After a "no" there is no second way.
            Some(NO_DEVICE | NOT_SET_UP) | None if ready != Some(YES) => password(owner, message),
            _ => false,
        }
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }

    /// Asks for the password of Windows, and tries to sign in with it.
    fn password(owner: HWND, message: &str) -> bool {
        let (message, title) = (wide(message), wide("Fang"));
        let info = CREDUI_INFOW {
            cbSize: size_of::<CREDUI_INFOW>() as u32,
            hwndParent: owner,
            pszMessageText: message.as_ptr(),
            pszCaptionText: title.as_ptr(),
            hbmBanner: null_mut(),
        };
        let (mut package, mut typed, mut size) = (0, null_mut(), 0);
        // SAFETY: all pointers are valid for the call. Afterwards `typed` is ours.
        let result = unsafe {
            CredUIPromptForWindowsCredentialsW(
                &info,
                0,
                &mut package,
                null(),
                0,
                &mut typed,
                &mut size,
                null_mut(),
                CREDUIWIN_ENUMERATE_CURRENT_USER,
            )
        };
        if result != 0 || typed.is_null() {
            return false;
        }
        const LONGEST: usize = 512;
        let mut user = [0u16; LONGEST];
        let mut domain = [0u16; LONGEST];
        let mut secret = Zeroizing::new([0u16; LONGEST]);
        let mut sizes = [LONGEST as u32; 3];
        // SAFETY: the sizes are those of the arrays, and `typed` has `size` bytes. It is
        // overwritten before it is given back.
        let worked = unsafe {
            let [a, b, c] = &mut sizes;
            let worked = CredUnPackAuthenticationBufferW(
                CRED_PACK_PROTECTED_CREDENTIALS,
                typed,
                size,
                user.as_mut_ptr(),
                a,
                domain.as_mut_ptr(),
                b,
                secret.as_mut_ptr(),
                c,
            );
            std::slice::from_raw_parts_mut(typed.cast::<u8>(), size as usize).zeroize();
            CoTaskMemFree(typed);
            worked
        };
        worked != 0 && signs_in(&mut user, &mut domain, &secret[..])
    }

    /// Whether this is the password of the user of this process, and not of another one.
    fn signs_in(user: &mut [u16], domain: &mut [u16], secret: &[u16]) -> bool {
        // The name often contains the domain: "PC\name".
        let mut name = user.as_ptr();
        if domain[0] == 0
            && let Some(at) = user.iter().position(|unit| *unit == u16::from(b'\\'))
        {
            domain[..at].copy_from_slice(&user[..at]);
            domain[at] = 0;
            name = user[at + 1..].as_ptr();
        }
        let mut token: HANDLE = null_mut();
        // SAFETY: all three texts end with a zero, because Windows wrote them or the arrays
        // were empty.
        let (result, error) = unsafe {
            let result = LogonUserW(
                name,
                if domain[0] == 0 {
                    null()
                } else {
                    domain.as_ptr()
                },
                secret.as_ptr(),
                LOGON32_LOGON_INTERACTIVE,
                LOGON32_PROVIDER_DEFAULT,
                &mut token,
            );
            (result, GetLastError())
        };
        if result == 0 {
            // An account without any password, with which Windows signs nobody in from a program.
            // If it is our own, there is nothing that could be asked for.
            return error == ERROR_ACCOUNT_RESTRICTION
                && secret[0] == 0
                && is_own_name(name, domain);
        }
        let user = user_of(token);
        // SAFETY: the handle is ours, and is closed once.
        unsafe { CloseHandle(token) };
        user.is_some() && user == own_user()
    }

    /// A security identifier, or something longer that starts with one.
    type Sid = [u64; 16];

    fn own_user() -> Option<Sid> {
        let mut own: HANDLE = null_mut();
        // SAFETY: the handle is closed once.
        unsafe {
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut own) == 0 {
                return None;
            }
            let user = user_of(own);
            CloseHandle(own);
            user
        }
    }

    fn user_of(token: HANDLE) -> Option<Sid> {
        // Aligned for the structure at its start; an identifier has at most 68 bytes.
        let mut about = [0u64; 32];
        let (mut size, mut user) = (0, Sid::default());
        // SAFETY: Windows writes at most the size of the array. It starts with a TOKEN_USER then,
        // whose identifier lies in the same array.
        unsafe {
            let room = size_of_val(&about) as u32;
            let to = about.as_mut_ptr().cast();
            if GetTokenInformation(token, TokenUser, to, room, &mut size) == 0 {
                return None;
            }
            let sid = (*about.as_ptr().cast::<TOKEN_USER>()).User.Sid;
            let room = size_of_val(&user) as u32;
            (CopySid(room, user.as_mut_ptr().cast(), sid) != 0).then_some(user)
        }
    }

    /// Whether `name` is the account of this process. Without a domain, a computer with the same
    /// name is found instead, and then the answer is "no".
    fn is_own_name(name: *const u16, domain: &[u16]) -> bool {
        // SAFETY: the name ends with a zero.
        let name = unsafe {
            let length = (0..).take_while(|at| *name.add(*at) != 0).count();
            std::slice::from_raw_parts(name, length)
        };
        let domain = domain.split(|unit| *unit == 0).next().unwrap_or_default();
        let mut full = Vec::new();
        if !domain.is_empty() {
            full.extend(domain);
            full.push(u16::from(b'\\'));
        }
        full.extend(name);
        full.push(0);
        let (mut user, mut found) = (Sid::default(), [0u16; 256]);
        let (mut size, mut length, mut kind) = (size_of::<Sid>() as u32, 256, 0);
        // SAFETY: the sizes are those of the arrays.
        let worked = unsafe {
            LookupAccountNameW(
                null(),
                full.as_ptr(),
                user.as_mut_ptr().cast(),
                &mut size,
                found.as_mut_ptr(),
                &mut length,
                &mut kind,
            )
        };
        worked != 0 && own_user().is_some_and(|own| own == user)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// The answer depends on the computer, but there has to be one. It shows no window.
        #[test]
        fn windows_tells_whether_hello_is_there() {
            let answer = std::thread::spawn(available).join().unwrap();
            assert!(matches!(answer, Some(0..=4)), "{answer:?}");
        }

        #[test]
        fn knows_its_own_user() {
            assert!(own_user().is_some());
            assert_eq!(user_of(null_mut()), None);
            let name = |text: &str| wide(text);
            let user = std::env::var("USERNAME").unwrap();
            let computer = std::env::var("USERDOMAIN").unwrap();
            assert!(is_own_name(name(&user).as_ptr(), &name(&computer)));
            assert!(!is_own_name(name("Guest").as_ptr(), &[0]));
            assert!(!is_own_name(name("nobody-with-this-name").as_ptr(), &[0]));
        }
    }
}
