//! The Microsoft RDP ActiveX control (the engine of `mstsc.exe`) in a child window of the
//! main window. The container is the `AtlAxWin` window class of the system `atl.dll`; the
//! control is driven late-bound through `IDispatch`, so no type library or generated bindings
//! are needed. Its events arrive through the `IMsTscAxEvents` connection point.
//! The password goes straight to the control (`ClearTextPassword`), never to disk.
//! It does not handle keyboard accelerators, and it opens nothing outside the main window.
//!
//! This module declares `unsafe`: COM, the ATL container and window calls.
#![allow(unsafe_code)]

use std::ffi::c_void;
use std::sync::{Arc, Mutex};

use windows::Win32::Foundation::{E_NOTIMPL, HMODULE, HWND};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
};
use windows::Win32::System::Com::{
    DISPATCH_FLAGS, DISPATCH_METHOD, DISPATCH_PROPERTYGET, DISPATCH_PROPERTYPUT, DISPPARAMS,
    EXCEPINFO, IConnectionPoint, IConnectionPointContainer, IDispatch, IDispatch_Impl, ITypeInfo,
};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::Ole::OleInitialize;
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, SW_HIDE, SW_SHOW, SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos,
    ShowWindow, WINDOW_EX_STYLE, WS_CHILD, WS_CLIPCHILDREN, WS_CLIPSIBLINGS,
};
use windows::core::{
    BSTR, Error, GUID, HRESULT, HSTRING, IUnknown, Interface, PCSTR, PCWSTR, Result, implement,
    interface, s, w,
};

use super::RdpJob;
use super::embedded::{
    DesktopSize, EmbeddedSession, PixelRect, RdpEvent, desktop_size, device_scale,
};

const LOCALE_USER_DEFAULT: u32 = 0x0400;
const DISPID_PROPERTYPUT: i32 = -3;

/// ProgID of the control. The unversioned name resolves to the newest installed version.
const CONTROL_PROGID: PCWSTR = w!("MsTscAx.MsTscAx");

type Waker = Arc<dyn Fn() + Send + Sync>;

/// One RDP session in a child window. Dropping it disconnects and destroys the window.
pub struct RdpControl {
    hwnd: HWND,
    control: IDispatch,
    events: Arc<Mutex<Vec<RdpEvent>>>,
    advise: Option<(IConnectionPoint, u32)>,
    /// Where the window was last put; `None` hidden.
    placed: Option<PixelRect>,
}

/// The outgoing dispinterface of the control (`IMsTscAxEvents`). The control asks the sink
/// for this exact IID, so a plain `IDispatch` is not enough.
#[interface("336D5562-EFA8-482E-8CB3-C5C0FC7A7DB6")]
unsafe trait IMsTscAxEvents: IDispatch {}

#[implement(IMsTscAxEvents)]
struct EventSink {
    events: Arc<Mutex<Vec<RdpEvent>>>,
    waker: Option<Waker>,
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
        // SAFETY: the control passes either null or a valid DISPPARAMS whose `rgvarg` holds
        // `cArgs` variants (in reverse order), alive for the whole call.
        let args: &[VARIANT] = unsafe {
            match params.as_ref() {
                Some(p) if !p.rgvarg.is_null() => {
                    std::slice::from_raw_parts(p.rgvarg, p.cArgs as usize)
                }
                _ => &[],
            }
        };
        // The first argument is the last one in the array.
        let code = args.last().and_then(|v| i32::try_from(v).ok()).unwrap_or(0);
        let event = match id {
            1 => RdpEvent::Connecting,
            2 => RdpEvent::Connected,
            3 => RdpEvent::LoginComplete,
            // The extended reason is read by `take_events`: the sink holds no control.
            4 => RdpEvent::Disconnected {
                reason: code,
                extended: 0,
            },
            5 => RdpEvent::FullScreen(true),
            6 => RdpEvent::FullScreen(false),
            10 => RdpEvent::FatalError { code },
            _ => RdpEvent::Other,
        };
        if let Ok(mut events) = self.events.lock() {
            events.push(event);
        }
        if let Some(wake) = &self.waker {
            wake();
        }
        Ok(())
    }
}

impl RdpControl {
    /// Creates the control inside `parent` (a window handle), sized to `area`, and starts
    /// connecting to the job's host. `waker` is called on every event.
    pub fn open(
        parent: isize,
        job: &RdpJob,
        area: PixelRect,
        pixels_per_point: f32,
        waker: Option<Waker>,
    ) -> Result<Self> {
        let control = Self::create(HWND(parent as *mut c_void), waker)?;
        control.configure(job, desktop_size(area, pixels_per_point))?;
        call(&control.control, "Connect", &mut [])?;
        Ok(control)
    }

    fn create(parent: HWND, waker: Option<Waker>) -> Result<Self> {
        // SAFETY: OleInitialize may be called more than once on the interface thread (the
        // window library already did); each call is balanced by the process exit.
        let _ = unsafe { OleInitialize(None) };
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
            // Hidden until placed. The window name is the ProgID: AtlAxWin creates and
            // in-place activates the control.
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
            if let Err(error) = get_control(hwnd, &mut raw).ok() {
                let _ = DestroyWindow(hwnd);
                return Err(error);
            }
            let unknown = IUnknown::from_raw(raw);
            let control: IDispatch = match unknown.cast() {
                Ok(control) => control,
                Err(error) => {
                    let _ = DestroyWindow(hwnd);
                    return Err(error);
                }
            };

            let events = Arc::new(Mutex::new(Vec::new()));
            let mut session = Self {
                hwnd,
                control: control.clone(),
                events: events.clone(),
                advise: None,
                placed: None,
            };
            // From here on, dropping `session` cleans up.
            let sink: IMsTscAxEvents = EventSink { events, waker }.into();
            let point = control
                .cast::<IConnectionPointContainer>()?
                .FindConnectionPoint(&IMsTscAxEvents::IID)?;
            let cookie = point.Advise(&sink)?;
            session.advise = Some((point, cookie));
            Ok(session)
        }
    }

    /// Server, user, password and the options of the host, as `mstsc` would use them.
    fn configure(&self, job: &RdpJob, size: DesktopSize) -> Result<()> {
        let host = &job.host;
        let control = &self.control;
        put(control, "Server", host.address.trim().into())?;
        put(control, "FullScreenTitle", host.name.as_str().into())?;
        put(control, "DesktopWidth", (size.width as i32).into())?;
        put(control, "DesktopHeight", (size.height as i32).into())?;
        if let Some(login) = &job.login {
            put(control, "UserName", login.user.as_str().into())?;
        }

        let advanced = IDispatch::try_from(&get(control, "AdvancedSettings9")?)?;
        if let Some(port) = host.port {
            put(&advanced, "RDPPort", i32::from(port).into())?;
        }
        put(&advanced, "EnableCredSspSupport", true.into())?;
        put(&advanced, "SmartSizing", true.into())?;
        put(&advanced, "EnableAutoReconnect", true.into())?;
        put(&advanced, "RedirectClipboard", host.rdp.clipboard.into())?;
        // As in the .rdp file: warn on certificate problems, the user decides.
        put(&advanced, "AuthenticationLevel", 2i32.into())?;
        if let Some(login) = &job.login {
            put(
                &advanced,
                "ClearTextPassword",
                login.password.as_str().into(),
            )?;
        }

        // [DA VERIFICARE] with a real gateway.
        if let Some(gateway) = host.rdp.gateway.as_deref().filter(|g| !g.trim().is_empty()) {
            let transport = IDispatch::try_from(&get(control, "TransportSettings2")?)?;
            put(&transport, "GatewayHostname", gateway.trim().into())?;
            put(&transport, "GatewayUsageMethod", 1i32.into())?;
            put(&transport, "GatewayProfileUsageMethod", 1i32.into())?;
            put(&transport, "GatewayCredsSource", 4i32.into())?;
            put(&transport, "GatewayCredSharing", 1i32.into())?;
        }
        Ok(())
    }
}

impl EmbeddedSession for RdpControl {
    fn take_events(&mut self) -> Vec<RdpEvent> {
        let mut events = self
            .events
            .lock()
            .map(|mut events| std::mem::take(&mut *events))
            .unwrap_or_default();
        for event in &mut events {
            if let RdpEvent::Disconnected { extended, .. } = event {
                *extended = extended_reason(&self.control);
            }
        }
        events
    }

    fn place(&mut self, bounds: Option<PixelRect>) {
        if bounds == self.placed {
            return;
        }
        // SAFETY: `hwnd` is the live child window owned by `self`.
        unsafe {
            match bounds {
                Some(rect) => {
                    let _ = SetWindowPos(
                        self.hwnd,
                        None,
                        rect.x,
                        rect.y,
                        rect.width,
                        rect.height,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                    let _ = ShowWindow(self.hwnd, SW_SHOW);
                }
                None => {
                    let _ = ShowWindow(self.hwnd, SW_HIDE);
                }
            }
        }
        self.placed = bounds;
    }

    fn resize_desktop(&mut self, size: DesktopSize) -> bool {
        // UpdateSessionDisplaySettings(desktop width, height, physical width, height,
        // orientation, desktop scale, device scale); arguments go in reverse order.
        let mut args = [
            VARIANT::from(device_scale(size.scale)),
            VARIANT::from(size.scale),
            VARIANT::from(0u32),
            VARIANT::from(0u32),
            VARIANT::from(0u32),
            VARIANT::from(size.height),
            VARIANT::from(size.width),
        ];
        call(&self.control, "UpdateSessionDisplaySettings", &mut args).is_ok()
    }

    fn full_screen(&mut self) {
        let _ = put(&self.control, "FullScreen", true.into());
    }

    fn screen(&self) -> Option<PixelRect> {
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: `hwnd` is the live child window owned by `self`; `info` is a valid
        // MONITORINFO with its size set, written by the call.
        let found = unsafe {
            let monitor = MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST);
            GetMonitorInfoW(monitor, &mut info).as_bool()
        };
        let rect = info.rcMonitor;
        found.then_some(PixelRect {
            x: rect.left,
            y: rect.top,
            width: rect.right - rect.left,
            height: rect.bottom - rect.top,
        })
    }

    fn disconnect_text(&self, reason: i32) -> String {
        let extended = extended_reason(&self.control);
        let mut args = [VARIANT::from(extended), VARIANT::from(reason)];
        invoke(
            &self.control,
            "GetErrorDescription",
            DISPATCH_METHOD,
            &mut args,
            false,
        )
        .ok()
        .and_then(|v| BSTR::try_from(&v).ok())
        .map(|text| text.display().to_string().trim().to_owned())
        .filter(|text| !text.is_empty())
        .unwrap_or_else(|| format!("codice {reason}, {extended}"))
    }
}

impl Drop for RdpControl {
    fn drop(&mut self) {
        let _ = call(&self.control, "Disconnect", &mut []);
        if let Some((point, cookie)) = self.advise.take() {
            // SAFETY: `cookie` came from `Advise` on this same connection point.
            let _ = unsafe { point.Unadvise(cookie) };
        }
        // SAFETY: `hwnd` was created by `create` and is destroyed exactly once, here.
        let _ = unsafe { DestroyWindow(self.hwnd) };
    }
}

/// Server-side reason of the last disconnection (0 = none).
fn extended_reason(control: &IDispatch) -> i32 {
    get(control, "ExtendedDisconnectReason")
        .and_then(|v| i32::try_from(&v))
        .unwrap_or(0)
}

/// # Safety
/// `module` must be a loaded module.
unsafe fn export(module: HMODULE, name: PCSTR) -> Result<unsafe extern "system" fn() -> isize> {
    // SAFETY: the caller passes a loaded module; `name` is NUL-terminated by `s!`.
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

/// Calls `name` with `args` (in reverse order, as `IDispatch` wants them).
fn invoke(
    object: &IDispatch,
    name: &str,
    flags: DISPATCH_FLAGS,
    args: &mut [VARIANT],
    property_put: bool,
) -> Result<VARIANT> {
    let id = dispid(object, name)?;
    let mut named = DISPID_PROPERTYPUT;
    let params = DISPPARAMS {
        rgvarg: if args.is_empty() {
            std::ptr::null_mut()
        } else {
            args.as_mut_ptr()
        },
        rgdispidNamedArgs: if property_put {
            &mut named
        } else {
            std::ptr::null_mut()
        },
        cArgs: args.len() as u32,
        cNamedArgs: u32::from(property_put),
    };
    let mut result = VARIANT::default();
    // SAFETY: `params` points to `args` and `named`, which outlive the call; `result` is a
    // valid VARIANT for the return value.
    unsafe {
        object.Invoke(
            id,
            &GUID::zeroed(),
            LOCALE_USER_DEFAULT,
            flags,
            &params,
            Some(&mut result),
            None,
            None,
        )?;
    }
    Ok(result)
}

fn get(object: &IDispatch, name: &str) -> Result<VARIANT> {
    invoke(object, name, DISPATCH_PROPERTYGET, &mut [], false)
}

fn put(object: &IDispatch, name: &str, value: VARIANT) -> Result<()> {
    invoke(object, name, DISPATCH_PROPERTYPUT, &mut [value], true).map(drop)
}

fn call(object: &IDispatch, name: &str, args: &mut [VARIANT]) -> Result<()> {
    invoke(object, name, DISPATCH_METHOD, args, false).map(drop)
}
