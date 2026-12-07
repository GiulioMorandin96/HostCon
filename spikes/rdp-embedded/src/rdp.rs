//! Hosts the Microsoft RDP ActiveX control (the engine of mstsc.exe) in a child window.
//! The container is the `AtlAxWin` window class from the system `atl.dll`; the control is
//! driven late-bound through `IDispatch`, so no type library or generated bindings are needed.
//! Events arrive through a connection point on the `IMsTscAxEvents` dispinterface.
//! Spike quality: no keyboard accelerators handling.

use std::ffi::c_void;
use std::sync::{Arc, Mutex};

use windows::Win32::Foundation::{E_NOTIMPL, HMODULE, HWND};
use windows::Win32::System::Com::{
    DISPATCH_FLAGS, DISPATCH_METHOD, DISPATCH_PROPERTYGET, DISPATCH_PROPERTYPUT, DISPPARAMS,
    EXCEPINFO, IConnectionPoint, IConnectionPointContainer, IDispatch, IDispatch_Impl, ITypeInfo,
};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, SW_HIDE, SW_SHOW, SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos,
    ShowWindow, WINDOW_EX_STYLE, WS_CHILD, WS_CLIPCHILDREN, WS_CLIPSIBLINGS,
};
use windows::core::{
    Error, GUID, HRESULT, HSTRING, IUnknown, Interface, PCSTR, PCWSTR, Result, implement,
    interface, s, w,
};

const LOCALE_USER_DEFAULT: u32 = 0x0400;
const DISPID_PROPERTYPUT: i32 = -3;

/// ProgID of the control. The unversioned name resolves to the newest installed version.
const CONTROL_PROGID: PCWSTR = w!("MsTscAx.MsTscAx");

pub struct RdpControl {
    hwnd: HWND,
    control: IDispatch,
    events: Arc<Mutex<Vec<Event>>>,
    advise: Option<(IConnectionPoint, u32)>,
}

/// Values of the control's `Connected` property.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Disconnected,
    Connected,
    Connecting,
    Unknown(i32),
}

/// One event fired by the control: its DISPID, a readable name and the arguments.
#[derive(Debug, Clone)]
pub struct Event {
    pub id: i32,
    pub name: &'static str,
    pub args: Vec<String>,
    /// First argument when it is an integer (the reason code of `OnDisconnected`).
    pub code: Option<i32>,
}

/// The outgoing dispinterface of the control (`IMsTscAxEvents`). The control asks the sink
/// for this exact IID, so a plain `IDispatch` is not enough.
#[interface("336D5562-EFA8-482E-8CB3-C5C0FC7A7DB6")]
unsafe trait IMsTscAxEvents: IDispatch {}

#[implement(IMsTscAxEvents)]
struct EventSink {
    events: Arc<Mutex<Vec<Event>>>,
}

impl IMsTscAxEvents_Impl for EventSink_Impl {}

impl IDispatch_Impl for EventSink_Impl {
    fn GetTypeInfoCount(&self) -> Result<u32> {
        Ok(0)
    }
    fn GetTypeInfo(&self, _: u32, _: u32) -> Result<ITypeInfo> {
        Err(E_NOTIMPL.into())
    }
    fn GetIDsOfNames(
        &self,
        _: *const GUID,
        _: *const PCWSTR,
        _: u32,
        _: u32,
        _: *mut i32,
    ) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn Invoke(
        &self,
        id: i32,
        _: *const GUID,
        _: u32,
        _: DISPATCH_FLAGS,
        params: *const DISPPARAMS,
        _: *mut VARIANT,
        _: *mut EXCEPINFO,
        _: *mut u32,
    ) -> Result<()> {
        // SAFETY: the caller passes a valid DISPPARAMS with `cArgs` variants (in reverse order).
        let args: &[VARIANT] = unsafe {
            match params.as_ref() {
                Some(p) if !p.rgvarg.is_null() => {
                    std::slice::from_raw_parts(p.rgvarg, p.cArgs as usize)
                }
                _ => &[],
            }
        };
        let event = Event {
            id,
            name: event_name(id),
            args: args.iter().rev().map(|v| format!("{v:?}")).collect(),
            code: args.last().and_then(|v| i32::try_from(v).ok()),
        };
        if let Ok(mut events) = self.events.lock() {
            events.push(event);
        }
        Ok(())
    }
}

fn event_name(id: i32) -> &'static str {
    match id {
        1 => "OnConnecting",
        2 => "OnConnected",
        3 => "OnLoginComplete",
        4 => "OnDisconnected",
        5 => "OnEnterFullScreenMode",
        6 => "OnLeaveFullScreenMode",
        10 => "OnFatalError",
        11 => "OnWarning",
        12 => "OnRemoteDesktopSizeChange",
        15 => "OnConfirmClose",
        17 => "OnAutoReconnecting",
        18 => "OnAuthenticationWarningDisplayed",
        19 => "OnAuthenticationWarningDismissed",
        22 => "OnLogonError",
        _ => "(altro)",
    }
}

impl RdpControl {
    pub fn create(parent: HWND) -> Result<Self> {
        // SAFETY: atl.dll is a system DLL; the two exports have the documented signatures
        // `BOOL AtlAxWinInit()` and `HRESULT AtlAxGetControl(HWND, IUnknown**)`.
        unsafe {
            let atl = LoadLibraryW(w!("atl.dll"))?;
            let init: unsafe extern "system" fn() -> i32 =
                std::mem::transmute(export(atl, s!("AtlAxWinInit"))?);
            let get_control: unsafe extern "system" fn(HWND, *mut *mut c_void) -> HRESULT =
                std::mem::transmute(export(atl, s!("AtlAxGetControl"))?);

            if init() == 0 {
                return Err(Error::from_thread());
            }
            // The window name is the ProgID: AtlAxWin creates and in-place activates the control.
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("AtlAxWin"),
                CONTROL_PROGID,
                WS_CHILD | WS_CLIPCHILDREN | WS_CLIPSIBLINGS,
                0,
                0,
                640,
                480,
                Some(parent),
                None,
                None,
                None,
            )?;

            let mut raw: *mut c_void = std::ptr::null_mut();
            get_control(hwnd, &mut raw).ok()?;
            let unknown = IUnknown::from_raw(raw);
            let control: IDispatch = unknown.cast()?;

            let events = Arc::new(Mutex::new(Vec::new()));
            let sink: IMsTscAxEvents = EventSink {
                events: events.clone(),
            }
            .into();
            let point = control
                .cast::<IConnectionPointContainer>()?
                .FindConnectionPoint(&IMsTscAxEvents::IID)?;
            let cookie = point.Advise(&sink)?;
            Ok(Self {
                hwnd,
                control,
                events,
                advise: Some((point, cookie)),
            })
        }
    }

    pub fn version(&self) -> String {
        get(&self.control, "Version")
            .map(|v| format!("{v:?}"))
            .unwrap_or_else(|e| format!("? ({e})"))
    }

    /// Starts a connection. The password goes straight to the control, never to disk.
    pub fn connect(&self, host: &str, user: &str, password: &str, size: (i32, i32)) -> Result<()> {
        put(&self.control, "Server", host.into())?;
        if !user.is_empty() {
            put(&self.control, "UserName", user.into())?;
        }
        put(&self.control, "DesktopWidth", size.0.into())?;
        put(&self.control, "DesktopHeight", size.1.into())?;

        let advanced = IDispatch::try_from(&get(&self.control, "AdvancedSettings9")?)?;
        put(&advanced, "EnableCredSspSupport", true.into())?;
        put(&advanced, "SmartSizing", true.into())?;
        if !password.is_empty() {
            put(&advanced, "ClearTextPassword", password.into())?;
        }
        call(&self.control, "Connect")
    }

    pub fn disconnect(&self) -> Result<()> {
        call(&self.control, "Disconnect")
    }

    pub fn state(&self) -> State {
        match get(&self.control, "Connected").and_then(|v| i32::try_from(&v)) {
            Ok(0) => State::Disconnected,
            Ok(1) => State::Connected,
            Ok(2) => State::Connecting,
            Ok(other) => State::Unknown(other),
            Err(_) => State::Unknown(-1),
        }
    }

    /// Events fired since the last call.
    pub fn take_events(&self) -> Vec<Event> {
        self.events
            .lock()
            .map(|mut events| std::mem::take(&mut *events))
            .unwrap_or_default()
    }

    /// Human-readable text for the reason code of `OnDisconnected`.
    pub fn error_description(&self, reason: i32) -> String {
        let extended = self.extended_disconnect_reason();
        // Arguments go in reverse order.
        let mut args = [VARIANT::from(extended), VARIANT::from(reason)];
        let params = DISPPARAMS {
            rgvarg: args.as_mut_ptr(),
            rgdispidNamedArgs: std::ptr::null_mut(),
            cArgs: 2,
            cNamedArgs: 0,
        };
        invoke(
            &self.control,
            "GetErrorDescription",
            DISPATCH_METHOD,
            &params,
        )
        .map(|v| format!("{v:?}"))
        .unwrap_or_else(|e| format!("? ({e})"))
    }

    /// Server-side reason of the last disconnection, as reported by the control (0 = none).
    pub fn extended_disconnect_reason(&self) -> i32 {
        get(&self.control, "ExtendedDisconnectReason")
            .and_then(|v| i32::try_from(&v))
            .unwrap_or(-1)
    }

    /// Position and size inside the parent window, in physical pixels.
    pub fn set_bounds(&self, x: i32, y: i32, width: i32, height: i32) {
        // SAFETY: `hwnd` is the live child window owned by `self`.
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                None,
                x,
                y,
                width.max(1),
                height.max(1),
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }

    pub fn set_visible(&self, visible: bool) {
        // SAFETY: `hwnd` is the live child window owned by `self`.
        unsafe {
            let _ = ShowWindow(self.hwnd, if visible { SW_SHOW } else { SW_HIDE });
        }
    }
}

impl Drop for RdpControl {
    fn drop(&mut self) {
        let _ = self.disconnect();
        if let Some((point, cookie)) = self.advise.take() {
            // SAFETY: `cookie` came from `Advise` on this same connection point.
            unsafe {
                let _ = point.Unadvise(cookie);
            }
        }
        // SAFETY: `hwnd` was created by us and is destroyed exactly once, here.
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

unsafe fn export(module: HMODULE, name: PCSTR) -> Result<unsafe extern "system" fn() -> isize> {
    // SAFETY: caller passes a loaded module and a NUL-terminated name.
    unsafe { GetProcAddress(module, name) }.ok_or_else(Error::from_thread)
}

fn dispid(object: &IDispatch, name: &str) -> Result<i32> {
    let wide = HSTRING::from(name);
    let names = [PCWSTR(wide.as_ptr())];
    let mut id = 0;
    // SAFETY: `names` and `id` outlive the call; one name, one id.
    unsafe {
        object.GetIDsOfNames(
            &GUID::zeroed(),
            names.as_ptr(),
            1,
            LOCALE_USER_DEFAULT,
            &mut id,
        )?;
    }
    Ok(id)
}

fn invoke(
    object: &IDispatch,
    name: &str,
    flags: DISPATCH_FLAGS,
    params: &DISPPARAMS,
) -> Result<VARIANT> {
    let id = dispid(object, name)?;
    let mut result = VARIANT::default();
    // SAFETY: `params` points to arguments that outlive the call; `result` is a valid VARIANT.
    unsafe {
        object.Invoke(
            id,
            &GUID::zeroed(),
            LOCALE_USER_DEFAULT,
            flags,
            params,
            Some(&mut result),
            None,
            None,
        )?;
    }
    Ok(result)
}

fn get(object: &IDispatch, name: &str) -> Result<VARIANT> {
    invoke(object, name, DISPATCH_PROPERTYGET, &DISPPARAMS::default())
}

fn put(object: &IDispatch, name: &str, value: VARIANT) -> Result<()> {
    let mut args = [value];
    let mut named = DISPID_PROPERTYPUT;
    let params = DISPPARAMS {
        rgvarg: args.as_mut_ptr(),
        rgdispidNamedArgs: &mut named,
        cArgs: 1,
        cNamedArgs: 1,
    };
    invoke(object, name, DISPATCH_PROPERTYPUT, &params).map(|_| ())
}

fn call(object: &IDispatch, name: &str) -> Result<()> {
    invoke(object, name, DISPATCH_METHOD, &DISPPARAMS::default()).map(|_| ())
}
