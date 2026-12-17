use std::{
    collections::{HashMap, HashSet, VecDeque},
    error::Error,
    fs,
    io::{self, BufRead, BufReader, Read, Write},
    os::unix::{fs::PermissionsExt, net::UnixListener},
    path::PathBuf,
    process::{Child, Command},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use serde_json::{json, Value};
#[cfg(feature = "drm")]
use signal_hook::{
    consts::signal::{SIGINT, SIGTERM},
    flag as signal_flag,
};
#[cfg(feature = "nested-winit")]
use smithay::backend::renderer::damage::OutputDamageTracker;
#[cfg(feature = "nested-winit")]
use smithay::output::Subpixel;
#[cfg(feature = "xwayland-compat")]
use smithay::wayland::selection::SelectionTarget;
use smithay::{
    backend::{
        allocator::{dmabuf::Dmabuf, Fourcc},
        input::{
            AbsolutePositionEvent, Axis, AxisSource, ButtonState as BackendButtonState, Event,
            InputBackend, InputEvent, KeyState as BackendKeyState, KeyboardKeyEvent,
            PointerAxisEvent, PointerButtonEvent, PointerMotionEvent,
        },
        renderer::{
            gles::{GlesMapping, GlesRenderer},
            utils::on_commit_buffer_handler,
            ExportMem, ImportDma, ImportEgl, ImportMemWl, TextureMapping,
        },
    },
    delegate_compositor, delegate_data_device, delegate_output, delegate_primary_selection,
    delegate_seat, delegate_shm, delegate_xdg_decoration, delegate_xdg_shell,
    desktop::{
        find_popup_root_surface, get_popup_toplevel_coords, layer_map_for_output,
        space::{space_render_elements, Space},
        LayerSurface, PopupKeyboardGrab, PopupKind, PopupManager, PopupPointerGrab, Window,
        WindowSurfaceType,
    },
    input::{
        keyboard::{keysyms, FilterResult, Keysym, XkbConfig},
        pointer::{
            AxisFrame, ButtonEvent, CursorImageStatus, Focus, GrabStartData, MotionEvent,
            PointerGrab, PointerHandle, PointerInnerHandle, RelativeMotionEvent,
        },
        Seat, SeatHandler, SeatState,
    },
    output::{Mode, Output, PhysicalProperties},
    reexports::{
        calloop::{
            generic::Generic, EventLoop, Interest, LoopHandle, Mode as CalloopMode, PostAction,
        },
        wayland_protocols::xdg::decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode as DecorationMode,
        wayland_protocols::xdg::shell::server::xdg_toplevel,
        wayland_server::{
            backend::{ClientData, ClientId, DisconnectReason, GlobalId},
            protocol::{wl_buffer::WlBuffer, wl_pointer, wl_shm, wl_surface::WlSurface},
            Client, DataInit, Dispatch, Display, DisplayHandle, GlobalDispatch, New, Resource,
            WEnum,
        },
    },
    utils::{Buffer, Logical, Point, Rectangle, Serial, Size, Transform},
    wayland::{
        buffer::BufferHandler,
        compositor::{self, CompositorClientState, CompositorHandler, CompositorState},
        dmabuf::{DmabufGlobal, DmabufHandler, DmabufState, ImportNotifier},
        output::{OutputHandler, OutputManagerState},
        seat::WaylandFocus,
        selection::{
            data_device::{
                set_data_device_focus, ClientDndGrabHandler, DataDeviceHandler, DataDeviceState,
                ServerDndGrabHandler,
            },
            primary_selection::{
                set_primary_focus, PrimarySelectionHandler, PrimarySelectionState,
            },
            SelectionHandler,
        },
        shell::wlr_layer::{Layer, WlrLayerShellHandler, WlrLayerShellState},
        shell::xdg::decoration::{XdgDecorationHandler, XdgDecorationState},
        shell::xdg::{
            PopupSurface, PositionerState, SurfaceCachedState, ToplevelSurface, XdgShellHandler,
            XdgShellState, XdgToplevelSurfaceData,
        },
        shm::{with_buffer_contents_mut, BufferData, ShmHandler, ShmState},
    },
};
#[cfg(feature = "nested-winit")]
use smithay::{
    backend::{
        renderer::gles::GlesTarget,
        winit::{self, WinitEvent, WinitGraphicsBackend},
    },
    reexports::winit::{
        dpi::LogicalSize, platform::pump_events::PumpStatus, window::WindowAttributes,
    },
};
#[cfg(feature = "xwayland-compat")]
use smithay::{
    wayland::xwayland_shell::{XWaylandShellHandler, XWaylandShellState},
    xwayland::{
        xwm::{Reorder, ResizeEdge, XwmId},
        X11Surface, X11Wm, XWayland, XWaylandClientData, XWaylandEvent, XwmHandler,
    },
};
#[cfg(feature = "xwayland-compat")]
use std::os::unix::io::OwnedFd;
#[cfg(feature = "xwayland-compat")]
use std::process::Stdio;
#[cfg(feature = "nested-winit")]
use std::thread;
use tracing::{info, warn};
use wayland_protocols_wlr::foreign_toplevel::v1::server::{
    zwlr_foreign_toplevel_handle_v1::{self, ZwlrForeignToplevelHandleV1},
    zwlr_foreign_toplevel_manager_v1::{self, ZwlrForeignToplevelManagerV1},
};
use wayland_protocols_wlr::screencopy::v1::server::{
    zwlr_screencopy_frame_v1::{self, ZwlrScreencopyFrameV1},
    zwlr_screencopy_manager_v1::{self, ZwlrScreencopyManagerV1},
};

const TOP_PANEL_HEIGHT: i32 = 50;
const HEADER_MENU_CLOSED_INPUT_HEIGHT: f64 = 112.0;
const HEADER_MENU_OPEN_INPUT_HEIGHT: f64 = 244.0;
const HEADER_WINDOW_TITLE: &str = "Flowork Spatial Header";

#[cfg(feature = "drm")]
use smithay::{
    backend::{
        allocator::{
            dmabuf::AsDmabuf,
            gbm::{GbmAllocator, GbmBufferFlags, GbmDevice},
            Buffer as AllocatorBuffer, Format as DrmFormat,
        },
        drm::{
            compositor::{FrameFlags, PrimaryPlaneElement},
            exporter::gbm::GbmFramebufferExporter,
            output::{DrmOutput, DrmOutputManager, DrmOutputRenderElements},
            DrmDevice, DrmDeviceFd, DrmDeviceNotifier, DrmEvent,
        },
        egl::{context::EGLContext, EGLDisplay},
        libinput::{LibinputInputBackend, LibinputSessionInterface},
        session::{
            libseat::{LibSeatSession, LibSeatSessionNotifier},
            Event as SessionEvent, Session,
        },
        udev::{all_gpus, primary_gpu},
    },
    reexports::{
        drm::control::{connector, Device as DrmControlDevice, ModeTypeFlags},
        input::{
            AccelProfile, Device as LibinputDevice, DeviceCapability, DeviceConfigResult, Libinput,
            ScrollMethod,
        },
    },
    utils::DeviceFd,
};

#[cfg(feature = "drm")]
use smithay::desktop::space::SpaceRenderElements;
#[cfg(feature = "drm")]
use smithay::{
    backend::renderer::element::{
        solid::{SolidColorBuffer, SolidColorRenderElement},
        surface::{render_elements_from_surface_tree, WaylandSurfaceRenderElement},
        Kind,
    },
    input::pointer::CursorImageSurfaceData,
};
#[cfg(feature = "drm")]
use std::io::IsTerminal;
#[cfg(feature = "drm")]
smithay::backend::renderer::element::render_elements! {
    DrmRenderElement<=GlesRenderer>;
    Space=SpaceRenderElements<GlesRenderer, WaylandSurfaceRenderElement<GlesRenderer>>,
    CursorSurface=WaylandSurfaceRenderElement<GlesRenderer>,
    CursorShape=SolidColorRenderElement,
}

#[derive(Default)]
struct ManagedWindowState {
    minimized: bool,
    restore_geometry: Option<Rectangle<i32, Logical>>,
    minimized_location: Option<Point<i32, Logical>>,
    fullscreen_restore_geometry: Option<Rectangle<i32, Logical>>,
}

struct SurfaceUnder {
    window: Option<Window>,
    surface: WlSurface,
    location: Point<i32, Logical>,
    keyboard_interactive: bool,
}

#[derive(Clone, Copy)]
enum DrmLaunchMode {
    BoundedTest,
    LoginSession,
}

#[cfg(feature = "drm")]
fn is_expected_bounded_test_terminal(terminal_name: &str, active_terminal: &str) -> bool {
    ["tty1", "tty3"].contains(&terminal_name) && active_terminal.trim() == terminal_name
}

#[cfg(feature = "drm")]
fn persistent_session_terminal(vt_number: &str) -> Option<&'static str> {
    match vt_number {
        "1" => Some("tty1"),
        "3" => Some("tty3"),
        _ => None,
    }
}

#[cfg(feature = "drm")]
fn process_matches_login_session(
    session_type: &str,
    process_session: u32,
    login_leader: u32,
    process_id: u32,
) -> bool {
    match session_type {
        "tty" => process_session == login_leader,
        "wayland" => process_session == process_id,
        _ => false,
    }
}

#[cfg(feature = "drm")]
fn parse_input_bool(value: &str) -> Option<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

#[cfg(feature = "drm")]
fn input_bool_setting(name: &str) -> Option<bool> {
    let value = std::env::var(name).ok()?;
    parse_input_bool(&value).or_else(|| {
        warn!("Ignoring invalid boolean input setting {name}={value:?}.");
        None
    })
}

fn parse_input_i32(value: &str, min: i32, max: i32) -> Option<i32> {
    let parsed = value.trim().parse::<i32>().ok()?;
    (min..=max).contains(&parsed).then_some(parsed)
}

#[cfg(feature = "drm")]
fn parse_pointer_accel_speed(value: &str) -> Option<f64> {
    let speed = value.trim().parse::<f64>().ok()?;
    (-1.0..=1.0).contains(&speed).then_some(speed)
}

#[cfg(feature = "drm")]
fn parse_pointer_accel_profile(value: &str) -> Option<AccelProfile> {
    match value.trim().to_ascii_lowercase().as_str() {
        "flat" => Some(AccelProfile::Flat),
        "adaptive" => Some(AccelProfile::Adaptive),
        _ => None,
    }
}

fn input_i32_setting(name: &str, default: i32, min: i32, max: i32) -> i32 {
    let Ok(value) = std::env::var(name) else {
        return default;
    };
    parse_input_i32(&value, min, max).unwrap_or_else(|| {
        warn!("Ignoring invalid input setting {name}={value:?}; expected {min}..={max}.");
        default
    })
}

#[cfg(feature = "drm")]
fn configure_libinput_device(device: &mut LibinputDevice) {
    if device.has_capability(DeviceCapability::Touch) {
        if let Some(enabled) = input_bool_setting("FLOWORK_TAP_TO_CLICK") {
            if device.config_tap_finger_count() > 0 {
                let result = device.config_tap_set_enabled(enabled);
                log_device_config_result(device, "tap-to-click", result);
            }
        }
        if let Some(enabled) = input_bool_setting("FLOWORK_NATURAL_SCROLLING") {
            if device.config_scroll_has_natural_scroll() {
                let result = device.config_scroll_set_natural_scroll_enabled(enabled);
                log_device_config_result(device, "natural scrolling", result);
            }
        }
        if let Some(enabled) = input_bool_setting("FLOWORK_DISABLE_WHILE_TYPING") {
            if device.config_dwt_is_available() {
                log_device_config_result(
                    device,
                    "disable-while-typing",
                    device.config_dwt_set_enabled(enabled),
                );
            }
        }
        if let Ok(value) = std::env::var("FLOWORK_SCROLL_METHOD") {
            let method = parse_scroll_method(&value);
            if method.is_none() {
                warn!("Ignoring invalid FLOWORK_SCROLL_METHOD={value:?}.");
            }
            if let Some(method) = method {
                let result = device.config_scroll_set_method(method);
                log_device_config_result(device, "scroll method", result);
            }
        }
    }

    if device.has_capability(DeviceCapability::Pointer) && device.config_accel_is_available() {
        if let Ok(value) = std::env::var("FLOWORK_POINTER_ACCEL_SPEED") {
            if let Some(speed) = parse_pointer_accel_speed(&value) {
                let result = device.config_accel_set_speed(speed);
                log_device_config_result(device, "pointer acceleration speed", result);
            } else {
                warn!("Ignoring invalid FLOWORK_POINTER_ACCEL_SPEED={value:?}; expected -1..=1.");
            }
        }
        if let Ok(value) = std::env::var("FLOWORK_POINTER_ACCEL_PROFILE") {
            let profile = parse_pointer_accel_profile(&value).or_else(|| {
                warn!("Ignoring invalid FLOWORK_POINTER_ACCEL_PROFILE={value:?}.");
                None
            });
            if let Some(profile) = profile {
                let result = device.config_accel_set_profile(profile);
                log_device_config_result(device, "pointer acceleration profile", result);
            }
        }
    }
}

#[cfg(feature = "drm")]
fn parse_scroll_method(value: &str) -> Option<ScrollMethod> {
    match value.trim().to_ascii_lowercase().as_str() {
        "none" => Some(ScrollMethod::NoScroll),
        "two-finger" => Some(ScrollMethod::TwoFinger),
        "edge" => Some(ScrollMethod::Edge),
        "button" => Some(ScrollMethod::OnButtonDown),
        _ => None,
    }
}

#[cfg(feature = "drm")]
fn log_device_config_result(device: &LibinputDevice, setting: &str, result: DeviceConfigResult) {
    if let Err(error) = result {
        warn!(
            "Could not apply {setting} to input device {:?}: {error:?}.",
            device.name()
        );
    }
}

#[cfg(feature = "drm")]
fn require_dedicated_tty(mode: DrmLaunchMode) -> Result<(), Box<dyn Error>> {
    if smithay::reexports::rustix::process::geteuid().is_root() {
        return Err("The DRM backend must not be run as root.".into());
    }
    let active_terminal = fs::read_to_string("/sys/class/tty/tty0/active")?;

    match mode {
        DrmLaunchMode::BoundedTest => {
            if !io::stdin().is_terminal() {
                return Err("DRM test requires an interactive tty1 or tty3 terminal.".into());
            }
            let terminal = fs::read_link("/proc/self/fd/0")?;
            let terminal_name = terminal
                .file_name()
                .and_then(|name| name.to_str())
                .ok_or("Could not identify the terminal attached to stdin.")?;
            if !is_expected_bounded_test_terminal(terminal_name, &active_terminal) {
                return Err(format!(
                    "DRM test is restricted to active /dev/tty1 or /dev/tty3; stdin is attached to {terminal_name} and the active VT is {}.",
                    active_terminal.trim()
                )
                .into());
            }
        }
        DrmLaunchMode::LoginSession => {
            let session_vt = std::env::var("XDG_VTNR")?;
            let session_tty = persistent_session_terminal(&session_vt)
                .ok_or("Persistent DRM mode only supports tty1 or tty3.")?;
            let session_type = std::env::var("XDG_SESSION_TYPE").unwrap_or_default();
            if !matches!(session_type.as_str(), "tty" | "wayland")
                || active_terminal.trim() != session_tty
            {
                return Err(format!(
                    "Persistent DRM mode requires the active local login session on {session_tty}."
                )
                .into());
            }

            let terminal = fs::read_link("/proc/self/fd/0")?;
            let terminal_name = terminal
                .file_name()
                .and_then(|name| name.to_str())
                .ok_or("Could not identify the login terminal attached to stdin.")?;
            if terminal_name != session_tty || !io::stdin().is_terminal() {
                return Err(format!(
                    "Persistent DRM mode must be launched directly by the {session_tty} login session."
                )
                .into());
            }

            let process_stat = fs::read_to_string("/proc/self/stat")?;
            let (_, process_fields) = process_stat
                .rsplit_once(')')
                .ok_or("Could not identify the login-session process.")?;
            let process_fields = process_fields.split_whitespace().collect::<Vec<_>>();
            let process_id = std::process::id();
            let process_session = process_fields
                .get(3)
                .ok_or("Could not identify the login-session ID.")?
                .parse::<u32>()?;

            let session_id = std::env::var("XDG_SESSION_ID")?;
            if session_id.is_empty() || !session_id.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err("The active logind session ID is missing or invalid.".into());
            }
            let session = Command::new("loginctl")
                .arg("show-session")
                .arg(&session_id)
                .arg("--no-pager")
                .args([
                    "-p", "User", "-p", "Seat", "-p", "VTNr", "-p", "TTY", "-p", "Type", "-p",
                    "Class", "-p", "Remote", "-p", "Active", "-p", "Leader",
                ])
                .output()?;
            if !session.status.success() {
                return Err("Could not verify the active logind session.".into());
            }
            let properties = String::from_utf8(session.stdout)?;
            let session_leader = properties
                .lines()
                .find_map(|line| line.strip_prefix("Leader="))
                .ok_or("Could not identify the active logind session leader.")?
                .parse::<u32>()?;
            if !process_matches_login_session(
                &session_type,
                process_session,
                session_leader,
                process_id,
            ) {
                return Err(
                    "Persistent DRM mode cannot be launched from a terminal inside another desktop."
                        .into(),
                );
            }
            let required_properties = [
                format!(
                    "User={}",
                    smithay::reexports::rustix::process::geteuid().as_raw()
                ),
                "Seat=seat0".to_owned(),
                format!("VTNr={session_vt}"),
                format!("TTY={session_tty}"),
                format!("Type={session_type}"),
                "Class=user".to_owned(),
                "Remote=no".to_owned(),
                "Active=yes".to_owned(),
            ];
            if required_properties
                .iter()
                .any(|property| !properties.lines().any(|line| line == property))
            {
                return Err(format!(
                    "Persistent DRM mode requires the active local user login on {session_tty}."
                )
                .into());
            }
        }
    }
    Ok(())
}

#[cfg(feature = "drm")]
fn find_connected_output(
    device: &DrmDevice,
) -> Result<
    (
        connector::Info,
        smithay::reexports::drm::control::crtc::Handle,
        smithay::reexports::drm::control::Mode,
    ),
    Box<dyn Error>,
> {
    let resources = device.resource_handles()?;
    for handle in resources.connectors() {
        let connector = match device.get_connector(*handle, true) {
            Ok(connector) => connector,
            Err(error) => {
                warn!("Could not inspect DRM connector {handle:?}: {error}");
                continue;
            }
        };
        if connector.state() != connector::State::Connected {
            continue;
        }

        let mode = connector
            .modes()
            .iter()
            .find(|mode| mode.mode_type().contains(ModeTypeFlags::PREFERRED))
            .or_else(|| connector.modes().first())
            .copied();
        let Some(mode) = mode else {
            warn!("Connected DRM connector {} has no usable modes.", connector);
            continue;
        };

        let crtc = connector.encoders().iter().find_map(|encoder_handle| {
            let encoder = device.get_encoder(*encoder_handle).ok()?;
            resources
                .filter_crtcs(encoder.possible_crtcs())
                .into_iter()
                .next()
        });
        if let Some(crtc) = crtc {
            return Ok((connector, crtc, mode));
        }
        warn!(
            "Connected DRM connector {} has no compatible CRTC.",
            connector
        );
    }

    Err("No connected DRM output with a compatible CRTC and mode was found.".into())
}

#[cfg(feature = "drm")]
fn create_drm_backend(
    display_handle: &DisplayHandle,
    launch_mode: DrmLaunchMode,
) -> Result<DrmStartup, Box<dyn Error>> {
    require_dedicated_tty(launch_mode)?;

    let (mut session, session_notifier) = LibSeatSession::new()?;
    if !session.is_active() {
        return Err("The libseat session is not active; DRM startup was refused.".into());
    }
    let seat = session.seat();
    let mut input_context =
        Libinput::new_with_udev::<LibinputSessionInterface<LibSeatSession>>(session.clone().into());
    input_context
        .udev_assign_seat(&seat)
        .map_err(|_| io::Error::other(format!("Could not assign libinput to {seat}.")))?;
    let mut candidate_paths = Vec::new();
    if let Some(path) = primary_gpu(&seat)? {
        candidate_paths.push(path);
    }
    for path in all_gpus(&seat)? {
        if !candidate_paths.iter().any(|candidate| candidate == &path) {
            candidate_paths.push(path);
        }
    }
    if candidate_paths.is_empty() {
        return Err(format!("No DRM GPU was found on {seat}").into());
    }

    let mut usable_device_path = None;
    for path in &candidate_paths {
        let probe_fd = match session.open(
            path,
            smithay::reexports::rustix::fs::OFlags::RDWR
                | smithay::reexports::rustix::fs::OFlags::CLOEXEC
                | smithay::reexports::rustix::fs::OFlags::NOCTTY
                | smithay::reexports::rustix::fs::OFlags::NONBLOCK,
        ) {
            Ok(fd) => fd,
            Err(error) => {
                warn!("Could not open candidate DRM device {}: {error}", path.display());
                continue;
            }
        };
        let probe_fd = DrmDeviceFd::new(DeviceFd::from(probe_fd));
        let (probe_device, probe_notifier) = match DrmDevice::new(probe_fd, false) {
            Ok(result) => result,
            Err(error) => {
                warn!(
                    "Could not initialize candidate DRM device {}: {error}",
                    path.display()
                );
                continue;
            }
        };
        match find_connected_output(&probe_device) {
            Ok(_) => {
                usable_device_path = Some(path.clone());
                drop(probe_notifier);
                break;
            }
            Err(error) => {
                warn!(
                    "Candidate DRM device {} has no usable output: {error}",
                    path.display()
                );
                drop(probe_notifier);
            }
        }
    }
    let device_path = usable_device_path.ok_or_else(|| {
        "No DRM GPU with a connected, usable output could be initialized.".to_string()
    })?;
    info!(
        "Opening DRM device {} through libseat on {seat}.",
        device_path.display()
    );
    let device_fd = session.open(
        &device_path,
        smithay::reexports::rustix::fs::OFlags::RDWR
            | smithay::reexports::rustix::fs::OFlags::CLOEXEC
            | smithay::reexports::rustix::fs::OFlags::NOCTTY
            | smithay::reexports::rustix::fs::OFlags::NONBLOCK,
    )?;
    let device_fd = DrmDeviceFd::new(DeviceFd::from(device_fd));
    let (device, device_notifier) = DrmDevice::new(device_fd.clone(), false)?;
    let (connector, crtc, drm_mode) = find_connected_output(&device)?;
    let connector_handle = connector.handle();

    let gbm = GbmDevice::new(device_fd.clone())?;
    let egl_display = unsafe { EGLDisplay::new(gbm.clone())? };
    let egl_context = EGLContext::new(&egl_display)?;
    let mut renderer = unsafe { GlesRenderer::new(egl_context)? };
    match renderer.bind_wl_display(display_handle) {
        Ok(()) => {}
        Err(smithay::backend::egl::Error::EglExtensionNotSupported(extensions))
            if extensions == &["EGL_WL_bind_wayland_display"] =>
        {
            warn!(
                "EGL_WL_bind_wayland_display is unavailable; legacy EGL-buffer import is disabled."
            );
        }
        Err(error) => return Err(error.into()),
    }
    let renderer_formats = renderer
        .egl_context()
        .dmabuf_render_formats()
        .iter()
        .copied()
        .collect::<Vec<DrmFormat>>();
    if renderer_formats.is_empty() {
        return Err("The DRM renderer reported no dmabuf render formats.".into());
    }

    let allocator = GbmAllocator::new(
        gbm.clone(),
        GbmBufferFlags::RENDERING | GbmBufferFlags::SCANOUT,
    );
    let exporter = GbmFramebufferExporter::new(gbm.clone(), None);
    let mut output_manager = DrmOutputManager::new(
        device,
        allocator,
        exporter,
        Some(gbm),
        [Fourcc::Argb8888, Fourcc::Xrgb8888],
        renderer_formats,
    );
    let (physical_width, physical_height) = connector.size().unwrap_or((0, 0));
    let output_name = format!(
        "{}-{}",
        connector.interface().as_str(),
        connector.interface_id()
    );
    let output = Output::new(
        output_name,
        PhysicalProperties {
            size: (physical_width as i32, physical_height as i32).into(),
            subpixel: connector.subpixel().into(),
            make: "Unknown".into(),
            model: "Flowork DRM".into(),
        },
    );
    let mode = Mode::from(drm_mode);
    output.set_preferred(mode);
    output.change_current_state(
        Some(mode),
        Some(Transform::Normal),
        None,
        Some((0, 0).into()),
    );

    type RenderElements = DrmRenderElement;
    let render_elements = DrmOutputRenderElements::<GlesRenderer, RenderElements>::default();
    let planes = output_manager.device().planes(&crtc)?;
    require_dedicated_tty(launch_mode)?;
    if !session.is_active() {
        return Err("The libseat session paused before DRM output initialization.".into());
    }
    let drm_output = output_manager.initialize_output(
        crtc,
        drm_mode,
        &[connector_handle],
        &output,
        Some(planes),
        &mut renderer,
        &render_elements,
    )?;

    Ok(DrmStartup {
        backend: DrmBackend {
            renderer,
            _session: session,
            device_fd,
            output_manager,
            output: drm_output,
            frame_pending: false,
            active: true,
        },
        output,
        session_notifier,
        device_notifier,
        input_context,
    })
}

#[derive(Debug, Default)]
struct WaylandClientState {
    compositor_state: CompositorClientState,
}

impl ClientData for WaylandClientState {
    fn initialized(&self, _client_id: ClientId) {}

    fn disconnected(&self, _client_id: ClientId, _reason: DisconnectReason) {}
}

struct FloworkState {
    display_handle: DisplayHandle,
    backend: GraphicsBackend,
    compositor_state: CompositorState,
    shm_state: ShmState,
    _screencopy_global: GlobalId,
    _foreign_toplevel_global: GlobalId,
    xdg_shell_state: XdgShellState,
    _xdg_decoration_state: XdgDecorationState,
    layer_shell_state: WlrLayerShellState,
    #[cfg(feature = "xwayland-compat")]
    xwayland_shell_state: XWaylandShellState,
    #[cfg(feature = "xwayland-compat")]
    xwm: Option<X11Wm>,
    dmabuf_state: DmabufState,
    _dmabuf_global: DmabufGlobal,
    _output_manager_state: OutputManagerState,
    data_device_state: DataDeviceState,
    primary_selection_state: PrimarySelectionState,
    seat_state: SeatState<Self>,
    seat: Seat<Self>,
    pointer: PointerHandle<Self>,
    cursor_image: CursorImageStatus,
    last_pointer_motion_time: u32,
    pointer_motion_logged: bool,
    pointer_hit_test_logged: bool,
    keyboard_input_logged: bool,
    mrflow_shortcut_key_held: bool,
    wayland_display: String,
    #[cfg(feature = "drm")]
    named_cursor_parts: Vec<(Point<i32, Logical>, SolidColorBuffer)>,
    popup_manager: PopupManager,
    input_serials: VecDeque<(Serial, WlSurface)>,
    output: Output,
    space: Space<Window>,
    #[cfg(feature = "nested-winit")]
    damage_tracker: OutputDamageTracker,
    shell_pid: Option<u32>,
    shell_executable: Option<std::ffi::OsString>,
    ipc_socket_path: Option<PathBuf>,
    shell_child: Option<Child>,
    exit_requested: bool,
    window_ids: Vec<(u64, Window)>,
    window_states: HashMap<u64, ManagedWindowState>,
    next_window_id: u64,
    focus_history: VecDeque<u64>,
    alt_tab_candidates: VecDeque<u64>,
    alt_tab_index: usize,
    alt_tab_active: bool,
    pending_screenshot: Option<PathBuf>,
    pending_screencopies: VecDeque<PendingScreencopy>,
    header_menu_open: bool,
    foreign_toplevel_managers: Vec<ZwlrForeignToplevelManagerV1>,
    foreign_toplevel_handles: HashMap<u64, Vec<ZwlrForeignToplevelHandleV1>>,
}

struct ScreencopyFrameData {
    region: Option<Rectangle<i32, Buffer>>,
    include_cursor: bool,
    copied: AtomicBool,
}

struct PendingScreencopy {
    frame: ZwlrScreencopyFrameV1,
    buffer: WlBuffer,
    region: Rectangle<i32, Buffer>,
    with_damage: bool,
}

enum NestedIpcRequest<'a> {
    List,
    Focus(&'a str),
    Minimize(&'a str),
    ToggleMaximize(&'a str),
    ToggleFullscreen(&'a str),
    Close(&'a str),
    Logout,
    Restart,
    Capture,
    HeaderMenu(bool),
    Invalid,
}

fn header_input_height(menu_open: bool) -> f64 {
    if menu_open {
        HEADER_MENU_OPEN_INPUT_HEIGHT
    } else {
        HEADER_MENU_CLOSED_INPUT_HEIGHT
    }
}

fn next_mru_index(current: usize, len: usize, reverse: bool) -> Option<usize> {
    if len < 2 || current >= len {
        return None;
    }
    Some(if reverse {
        (current + len - 1) % len
    } else {
        (current + 1) % len
    })
}

fn foreign_toplevel_state_bytes(
    maximized: bool,
    minimized: bool,
    focused: bool,
    fullscreen: bool,
) -> Vec<u8> {
    let mut states = Vec::new();
    for (enabled, state) in [
        (maximized, zwlr_foreign_toplevel_handle_v1::State::Maximized),
        (minimized, zwlr_foreign_toplevel_handle_v1::State::Minimized),
        (focused, zwlr_foreign_toplevel_handle_v1::State::Activated),
        (
            fullscreen,
            zwlr_foreign_toplevel_handle_v1::State::Fullscreen,
        ),
    ] {
        if enabled {
            states.extend_from_slice(&(state as u32).to_ne_bytes());
        }
    }
    states
}

fn parse_nested_ipc_request(request: &str) -> NestedIpcRequest<'_> {
    let mut fields = request.split('\t');
    match (fields.next(), fields.next(), fields.next(), fields.next()) {
        (Some("list"), None, None, None) => NestedIpcRequest::List,
        (Some("focus"), Some(id), None, None) => NestedIpcRequest::Focus(id),
        (Some("minimize"), Some(id), None, None) => NestedIpcRequest::Minimize(id),
        (Some("toggle-maximize"), Some(id), None, None) => NestedIpcRequest::ToggleMaximize(id),
        (Some("toggle-fullscreen"), Some(id), None, None) => NestedIpcRequest::ToggleFullscreen(id),
        (Some("close"), Some(id), None, None) => NestedIpcRequest::Close(id),
        (Some("logout"), None, None, None) => NestedIpcRequest::Logout,
        (Some("restart"), None, None, None) => NestedIpcRequest::Restart,
        (Some("capture"), None, None, None) => NestedIpcRequest::Capture,
        (Some("header-menu"), Some("open"), None, None) => NestedIpcRequest::HeaderMenu(true),
        (Some("header-menu"), Some("closed"), None, None) => NestedIpcRequest::HeaderMenu(false),
        _ => NestedIpcRequest::Invalid,
    }
}

#[cfg(feature = "drm")]
type FloworkDrmOutputManager = DrmOutputManager<
    GbmAllocator<DrmDeviceFd>,
    GbmFramebufferExporter<DrmDeviceFd>,
    (),
    DrmDeviceFd,
>;

#[cfg(feature = "drm")]
type FloworkDrmOutput =
    DrmOutput<GbmAllocator<DrmDeviceFd>, GbmFramebufferExporter<DrmDeviceFd>, (), DrmDeviceFd>;

#[cfg(feature = "drm")]
struct DrmStartup {
    backend: DrmBackend,
    output: Output,
    session_notifier: LibSeatSessionNotifier,
    device_notifier: DrmDeviceNotifier,
    input_context: Libinput,
}

#[cfg(feature = "drm")]
struct DrmBackend {
    renderer: GlesRenderer,
    _session: LibSeatSession,
    device_fd: DrmDeviceFd,
    output_manager: FloworkDrmOutputManager,
    output: FloworkDrmOutput,
    frame_pending: bool,
    active: bool,
}

#[allow(clippy::large_enum_variant)]
enum GraphicsBackend {
    #[cfg(feature = "nested-winit")]
    Winit(WinitGraphicsBackend<GlesRenderer>),
    #[cfg(feature = "drm")]
    Drm(DrmBackend),
}

impl GraphicsBackend {
    fn renderer(&mut self) -> &mut GlesRenderer {
        match self {
            #[cfg(feature = "nested-winit")]
            Self::Winit(backend) => backend.renderer(),
            #[cfg(feature = "drm")]
            Self::Drm(backend) => &mut backend.renderer,
        }
    }
}

struct SocketPathCleanup(PathBuf);

impl Drop for SocketPathCleanup {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_file(&self.0) {
            if error.kind() != io::ErrorKind::NotFound {
                warn!("Could not remove nested shell IPC socket: {error}");
            }
        }
    }
}

struct WindowResize {
    toplevel: ToplevelSurface,
    edges: xdg_toplevel::ResizeEdge,
    initial_size: Size<i32, Logical>,
    min_size: Size<i32, Logical>,
    max_size: Size<i32, Logical>,
}

fn application_work_area(output_geometry: Rectangle<i32, Logical>) -> Rectangle<i32, Logical> {
    let panel_height = TOP_PANEL_HEIGHT.min(output_geometry.size.h.saturating_sub(1).max(0));
    Rectangle::new(
        (
            output_geometry.loc.x,
            output_geometry.loc.y.saturating_add(panel_height),
        )
            .into(),
        (
            output_geometry.size.w.max(0),
            output_geometry.size.h.saturating_sub(panel_height).max(1),
        )
            .into(),
    )
}

fn centered_window_location(
    work_area: Rectangle<i32, Logical>,
    window_size: Size<i32, Logical>,
) -> Point<i32, Logical> {
    let horizontal_space = work_area.size.w.saturating_sub(window_size.w).max(0);
    let vertical_space = work_area.size.h.saturating_sub(window_size.h).max(0);
    (
        work_area.loc.x.saturating_add(horizontal_space / 2),
        work_area.loc.y.saturating_add(vertical_space / 2),
    )
        .into()
}

#[cfg(feature = "xwayland-compat")]
fn clamp_window_location(
    work_area: Rectangle<i32, Logical>,
    location: Point<i32, Logical>,
    window_size: Size<i32, Logical>,
) -> Point<i32, Logical> {
    let max_x = work_area
        .loc
        .x
        .saturating_add(work_area.size.w.saturating_sub(window_size.w).max(0));
    let max_y = work_area
        .loc
        .y
        .saturating_add(work_area.size.h.saturating_sub(window_size.h).max(0));
    (
        location.x.clamp(work_area.loc.x, max_x),
        location.y.clamp(work_area.loc.y, max_y),
    )
        .into()
}

struct WindowInteractiveGrab {
    start_data: GrabStartData<FloworkState>,
    window: Window,
    initial_location: Point<i32, Logical>,
    resize: Option<WindowResize>,
}

fn resized_window_geometry(
    initial_location: Point<i32, Logical>,
    initial_size: Size<i32, Logical>,
    delta: Point<i32, Logical>,
    edges: xdg_toplevel::ResizeEdge,
    min_size: Size<i32, Logical>,
    max_size: Size<i32, Logical>,
) -> (Point<i32, Logical>, Size<i32, Logical>) {
    let resize_left = matches!(
        edges,
        xdg_toplevel::ResizeEdge::TopLeft
            | xdg_toplevel::ResizeEdge::Left
            | xdg_toplevel::ResizeEdge::BottomLeft
    );
    let resize_right = matches!(
        edges,
        xdg_toplevel::ResizeEdge::TopRight
            | xdg_toplevel::ResizeEdge::Right
            | xdg_toplevel::ResizeEdge::BottomRight
    );
    let resize_top = matches!(
        edges,
        xdg_toplevel::ResizeEdge::TopLeft
            | xdg_toplevel::ResizeEdge::Top
            | xdg_toplevel::ResizeEdge::TopRight
    );
    let resize_bottom = matches!(
        edges,
        xdg_toplevel::ResizeEdge::BottomLeft
            | xdg_toplevel::ResizeEdge::Bottom
            | xdg_toplevel::ResizeEdge::BottomRight
    );

    let width = if resize_left {
        initial_size.w.saturating_sub(delta.x)
    } else if resize_right {
        initial_size.w.saturating_add(delta.x)
    } else {
        initial_size.w
    };
    let height = if resize_top {
        initial_size.h.saturating_sub(delta.y)
    } else if resize_bottom {
        initial_size.h.saturating_add(delta.y)
    } else {
        initial_size.h
    };
    let size = constrain_window_size((width, height), min_size, max_size);
    let width = size.w;
    let height = size.h;

    let location = (
        initial_location.x
            + if resize_left {
                initial_size.w - width
            } else {
                0
            },
        initial_location.y
            + if resize_top {
                initial_size.h - height
            } else {
                0
            },
    )
        .into();
    (location, (width, height).into())
}

fn clamp_resize_dimension(size: i32, client_min: i32, client_max: i32) -> i32 {
    const MIN_WINDOW_SIZE: i32 = 64;

    let min = client_min.max(MIN_WINDOW_SIZE);
    let max = if client_max > 0 {
        client_max.max(min)
    } else {
        i32::MAX
    };
    size.clamp(min, max)
}

fn constrain_window_size(
    size: (i32, i32),
    min_size: Size<i32, Logical>,
    max_size: Size<i32, Logical>,
) -> Size<i32, Logical> {
    (
        clamp_resize_dimension(size.0, min_size.w, max_size.w),
        clamp_resize_dimension(size.1, min_size.h, max_size.h),
    )
        .into()
}

fn clamp_pointer_location(
    current: Point<f64, Logical>,
    delta: Point<f64, Logical>,
    output_geometry: Rectangle<i32, Logical>,
) -> Point<f64, Logical> {
    let max_x = (output_geometry.loc.x + output_geometry.size.w.saturating_sub(1))
        .max(output_geometry.loc.x) as f64;
    let max_y = (output_geometry.loc.y + output_geometry.size.h.saturating_sub(1))
        .max(output_geometry.loc.y) as f64;
    (
        (current.x + delta.x).clamp(output_geometry.loc.x as f64, max_x),
        (current.y + delta.y).clamp(output_geometry.loc.y as f64, max_y),
    )
        .into()
}

#[cfg(feature = "drm")]
fn compose_render_elements<E>(mut cursor_elements: Vec<E>, space_elements: Vec<E>) -> Vec<E> {
    cursor_elements.extend(space_elements);
    cursor_elements
}

fn configure_nested_wayland_client(command: &mut Command, socket_name: &str) {
    command
        .env("WAYLAND_DISPLAY", socket_name)
        .env_remove("DISPLAY");
}

fn toplevel_size_hints(surface: &WlSurface) -> (Size<i32, Logical>, Size<i32, Logical>) {
    compositor::with_states(surface, |states| {
        let mut cached_state = states.cached_state.get::<SurfaceCachedState>();
        let current = cached_state.current();
        (current.min_size, current.max_size)
    })
}

impl PointerGrab<FloworkState> for WindowInteractiveGrab {
    fn motion(
        &mut self,
        data: &mut FloworkState,
        handle: &mut PointerInnerHandle<'_, FloworkState>,
        _focus: Option<(WlSurface, Point<f64, Logical>)>,
        event: &MotionEvent,
    ) {
        let delta = (event.location - self.start_data.location).to_i32_round();
        let location = if let Some(resize) = &self.resize {
            let (location, size) = resized_window_geometry(
                self.initial_location,
                resize.initial_size,
                delta,
                resize.edges,
                resize.min_size,
                resize.max_size,
            );
            data.space.map_element(self.window.clone(), location, false);
            resize.toplevel.with_pending_state(|state| {
                state.size = Some(size);
                state.states.set(xdg_toplevel::State::Resizing);
            });
            resize.toplevel.send_pending_configure();
            location
        } else {
            let location = self.initial_location + delta;
            data.space.map_element(self.window.clone(), location, false);
            location
        };
        let location_delta = location - self.initial_location;
        let focus = self
            .start_data
            .focus
            .as_ref()
            .map(|(surface, focus_location)| {
                (surface.clone(), *focus_location + location_delta.to_f64())
            });
        handle.motion(data, focus, event);
    }

    fn relative_motion(
        &mut self,
        data: &mut FloworkState,
        handle: &mut PointerInnerHandle<'_, FloworkState>,
        _focus: Option<(WlSurface, Point<f64, Logical>)>,
        event: &RelativeMotionEvent,
    ) {
        handle.relative_motion(data, None, event);
    }

    fn button(
        &mut self,
        data: &mut FloworkState,
        handle: &mut PointerInnerHandle<'_, FloworkState>,
        event: &ButtonEvent,
    ) {
        handle.button(data, event);
        if event.button == self.start_data.button && event.state == BackendButtonState::Released {
            handle.unset_grab(self, data, event.serial, event.time, false);
        }
    }

    fn axis(
        &mut self,
        _data: &mut FloworkState,
        _handle: &mut PointerInnerHandle<'_, FloworkState>,
        _details: AxisFrame,
    ) {
    }

    fn frame(
        &mut self,
        data: &mut FloworkState,
        handle: &mut PointerInnerHandle<'_, FloworkState>,
    ) {
        handle.frame(data);
    }

    fn gesture_swipe_begin(
        &mut self,
        _data: &mut FloworkState,
        _handle: &mut PointerInnerHandle<'_, FloworkState>,
        _event: &smithay::input::pointer::GestureSwipeBeginEvent,
    ) {
    }

    fn gesture_swipe_update(
        &mut self,
        _data: &mut FloworkState,
        _handle: &mut PointerInnerHandle<'_, FloworkState>,
        _event: &smithay::input::pointer::GestureSwipeUpdateEvent,
    ) {
    }

    fn gesture_swipe_end(
        &mut self,
        _data: &mut FloworkState,
        _handle: &mut PointerInnerHandle<'_, FloworkState>,
        _event: &smithay::input::pointer::GestureSwipeEndEvent,
    ) {
    }

    fn gesture_pinch_begin(
        &mut self,
        _data: &mut FloworkState,
        _handle: &mut PointerInnerHandle<'_, FloworkState>,
        _event: &smithay::input::pointer::GesturePinchBeginEvent,
    ) {
    }

    fn gesture_pinch_update(
        &mut self,
        _data: &mut FloworkState,
        _handle: &mut PointerInnerHandle<'_, FloworkState>,
        _event: &smithay::input::pointer::GesturePinchUpdateEvent,
    ) {
    }

    fn gesture_pinch_end(
        &mut self,
        _data: &mut FloworkState,
        _handle: &mut PointerInnerHandle<'_, FloworkState>,
        _event: &smithay::input::pointer::GesturePinchEndEvent,
    ) {
    }

    fn gesture_hold_begin(
        &mut self,
        _data: &mut FloworkState,
        _handle: &mut PointerInnerHandle<'_, FloworkState>,
        _event: &smithay::input::pointer::GestureHoldBeginEvent,
    ) {
    }

    fn gesture_hold_end(
        &mut self,
        _data: &mut FloworkState,
        _handle: &mut PointerInnerHandle<'_, FloworkState>,
        _event: &smithay::input::pointer::GestureHoldEndEvent,
    ) {
    }

    fn start_data(&self) -> &GrabStartData<FloworkState> {
        &self.start_data
    }

    fn unset(&mut self, _data: &mut FloworkState) {
        if let Some(resize) = &self.resize {
            resize.toplevel.with_pending_state(|state| {
                state.states.unset(xdg_toplevel::State::Resizing);
            });
            resize.toplevel.send_pending_configure();
        }
    }
}

impl FloworkState {
    fn initial_window_size(&self) -> Option<Size<i32, Logical>> {
        let output_geometry = self.space.output_geometry(&self.output)?;
        if output_geometry.size.w <= 0 || output_geometry.size.h <= 0 {
            return None;
        }

        let work_area = application_work_area(output_geometry);
        Some(
            (
                (work_area.size.w.saturating_mul(4) / 5).max(1),
                (work_area.size.h.saturating_mul(4) / 5).max(1),
            )
                .into(),
        )
    }

    fn initial_shell_window_size(&self) -> Option<Size<i32, Logical>> {
        let size = self.space.output_geometry(&self.output)?.size;
        (size.w > 0 && size.h > 0).then_some(size)
    }

    fn is_shell_window(&self, window: &Window) -> bool {
        let Some(expected_pid) = self.shell_pid.and_then(|pid| i32::try_from(pid).ok()) else {
            return false;
        };
        window
            .wl_surface()
            .and_then(|surface| surface.client())
            .and_then(|client| client.get_credentials(&self.display_handle).ok())
            .is_some_and(|credentials| credentials.pid == expected_pid)
    }

    fn is_header_shell_window(&self, window: &Window) -> bool {
        if !self.is_shell_window(window) {
            return false;
        }
        let Some(surface) = window.wl_surface() else {
            return false;
        };
        compositor::with_states(&surface, |states| {
            states
                .data_map
                .get::<XdgToplevelSurfaceData>()
                .and_then(|attributes| attributes.lock().ok())
                .is_some_and(|attributes| attributes.title.as_deref() == Some(HEADER_WINDOW_TITLE))
        })
    }

    fn is_shell_surface(&self, surface: &WlSurface) -> bool {
        self.space
            .elements()
            .find(|window| window.wl_surface().as_deref() == Some(surface))
            .is_some_and(|window| self.is_shell_window(window))
    }

    fn spawn_nested_shell(&mut self, x11_display: Option<&str>) -> Result<(), Box<dyn Error>> {
        if self.shell_child.is_some() {
            return Ok(());
        }
        let Some(executable) = self.shell_executable.take() else {
            return Ok(());
        };

        let mut command = Command::new(executable);
        configure_nested_wayland_client(&mut command, &self.wayland_display);
        command.env("FLOWORK_NESTED_SHELL", "1");
        if let Some(display) = x11_display {
            command.env("FLOWORK_NESTED_X11_DISPLAY", display);
        }
        if let Some(path) = &self.ipc_socket_path {
            command.env("FLOWORK_NESTED_IPC_SOCKET", path);
        }
        let child = command.spawn()?;
        self.shell_pid = Some(child.id());
        info!("Started nested shell client pid={}", child.id());
        self.shell_child = Some(child);
        Ok(())
    }

    #[cfg(feature = "xwayland-compat")]
    fn map_x11_window(&mut self, surface: X11Surface, location: Option<Point<i32, Logical>>) {
        let existing_window = self
            .space
            .elements()
            .find(|window| window.x11_surface() == Some(&surface))
            .cloned();
        let existing_location = existing_window
            .as_ref()
            .and_then(|window| self.space.element_location(window));
        let is_new_window = existing_window.is_none();
        let window = existing_window.unwrap_or_else(|| Window::new_x11_window(surface.clone()));
        if !self
            .window_ids
            .iter()
            .any(|(_, tracked_window)| tracked_window == &window)
        {
            let id = self.next_window_id;
            self.next_window_id = self.next_window_id.saturating_add(1);
            self.window_ids.push((id, window.clone()));
            self.window_states.insert(id, ManagedWindowState::default());
        }

        let work_area = self
            .space
            .output_geometry(&self.output)
            .map(application_work_area);
        if is_new_window && !surface.is_override_redirect() {
            if let Some(work_area) = work_area {
                let geometry = Rectangle::new(
                    (0, 0).into(),
                    (
                        work_area.size.w.saturating_mul(4) / 5,
                        work_area.size.h.saturating_mul(4) / 5,
                    )
                        .into(),
                );
                if let Err(error) = surface.configure(geometry) {
                    warn!(
                        "Could not set initial X11 window {} size: {error}",
                        surface.window_id()
                    );
                }
            }
        }
        let requested_location = location
            .or(existing_location)
            .unwrap_or_else(|| self.new_window_location());
        let location = match work_area {
            Some(area) if surface.is_override_redirect() => {
                clamp_window_location(area, requested_location, surface.geometry().size)
            }
            Some(area) => centered_window_location(area, surface.geometry().size),
            None => requested_location,
        };
        self.space.map_element(window.clone(), location, true);
        self.raise_header_shell_window();
        info!(
            "Mapped X11 window {} ({}) at {},{}",
            surface.window_id(),
            surface.title(),
            location.x,
            location.y
        );
        if let Some(surface) = window.wl_surface().map(|surface| surface.into_owned()) {
            window.set_activated(true);
            if let Some(keyboard) = self.seat.get_keyboard() {
                keyboard.set_focus(
                    self,
                    Some(surface),
                    smithay::utils::SERIAL_COUNTER.next_serial(),
                );
            }
        }
    }

    #[cfg(feature = "xwayland-compat")]
    fn unmap_x11_window(&mut self, surface: &X11Surface) {
        let window = self
            .space
            .elements()
            .find(|window| window.x11_surface() == Some(surface))
            .cloned();
        if let Some(window) = window {
            self.space.unmap_elem(&window);
        }
        self.window_ids
            .retain(|(_, window)| window.x11_surface() != Some(surface));
        let live_ids = self
            .window_ids
            .iter()
            .map(|(id, _)| *id)
            .collect::<HashSet<_>>();
        self.window_states.retain(|id, _| live_ids.contains(id));
        self.restore_keyboard_focus();
    }

    fn restore_keyboard_focus(&mut self) {
        let focus = self
            .space
            .elements()
            .rev()
            .find_map(|window| window.wl_surface().map(|surface| surface.into_owned()));
        if let Some(keyboard) = self.seat.get_keyboard() {
            keyboard.set_focus(self, focus, smithay::utils::SERIAL_COUNTER.next_serial());
        }
    }

    fn handle_xdg_toplevel_action(&mut self, surface: &ToplevelSurface, action: &str) {
        let Some(id) = self
            .window_ids
            .iter()
            .find(|(_, window)| {
                window
                    .wl_surface()
                    .is_some_and(|managed_surface| managed_surface.as_ref() == surface.wl_surface())
            })
            .map(|(id, _)| *id)
        else {
            warn!("Ignoring {action} request for an unmanaged xdg_toplevel.");
            return;
        };
        if let Err(error) = self.handle_nested_window_action(action, &id.to_string()) {
            warn!("Could not handle xdg_toplevel {action} request: {error}");
        }
    }

    fn cycle_focus_mru(&mut self, reverse: bool) {
        if !self.alt_tab_active {
            let mut candidates = self
                .focus_history
                .iter()
                .rev()
                .copied()
                .filter(|id| {
                    self.window_ids
                        .iter()
                        .find(|(window_id, _)| window_id == id)
                        .is_some_and(|(_, window)| {
                            !self.is_shell_window(window)
                                && self.space.element_location(window).is_some()
                        })
                })
                .collect::<VecDeque<_>>();
            for (id, window) in self.window_ids.iter().rev() {
                if !self.is_shell_window(window)
                    && self.space.element_location(window).is_some()
                    && !candidates.contains(id)
                {
                    candidates.push_back(*id);
                }
            }
            let focused_id = self.seat.get_keyboard().and_then(|keyboard| {
                let focus = keyboard.current_focus()?;
                self.window_ids
                    .iter()
                    .find(|(_, window)| {
                        window
                            .wl_surface()
                            .is_some_and(|surface| surface.as_ref() == &focus)
                    })
                    .map(|(id, _)| *id)
            });
            self.alt_tab_index = focused_id
                .and_then(|id| candidates.iter().position(|candidate| *candidate == id))
                .unwrap_or(0);
            if candidates.len() < 2 {
                self.alt_tab_candidates.clear();
                self.alt_tab_index = 0;
                return;
            }
            self.alt_tab_candidates = candidates;
            self.alt_tab_active = true;
        }

        let Some(next_index) =
            next_mru_index(self.alt_tab_index, self.alt_tab_candidates.len(), reverse)
        else {
            return;
        };
        self.alt_tab_index = next_index;
        if let Some(id) = self.alt_tab_candidates.get(self.alt_tab_index) {
            if let Err(error) = self.handle_nested_window_action("focus", &id.to_string()) {
                warn!("Could not switch to the next MRU window: {error}");
            }
        }
    }

    fn finish_alt_tab_cycle(&mut self) {
        self.alt_tab_active = false;
        self.alt_tab_candidates.clear();
        self.alt_tab_index = 0;
    }

    fn nested_windows(&self) -> Vec<Value> {
        self.window_ids
            .iter()
            .filter_map(|(id, window)| {
                if self.is_shell_window(window) {
                    return None;
                }
                let surface = window.wl_surface()?;
                let state = self.window_states.get(id);
                #[cfg(feature = "xwayland-compat")]
                let (title, app_id) = if let Some(x11_surface) = window.x11_surface() {
                    let title = x11_surface.title();
                    let app_id = x11_surface.class();
                    (Some(title), Some(app_id))
                } else {
                    compositor::with_states(&surface, |states| {
                        let attributes = states
                            .data_map
                            .get::<XdgToplevelSurfaceData>()
                            .expect("xdg_toplevel surface has role attributes")
                            .lock()
                            .expect("xdg_toplevel attributes lock is not poisoned");
                        (attributes.title.clone(), attributes.app_id.clone())
                    })
                };
                #[cfg(not(feature = "xwayland-compat"))]
                let (title, app_id) = compositor::with_states(&surface, |states| {
                    let attributes = states
                        .data_map
                        .get::<XdgToplevelSurfaceData>()
                        .expect("xdg_toplevel surface has role attributes")
                        .lock()
                        .expect("xdg_toplevel attributes lock is not poisoned");
                    (attributes.title.clone(), attributes.app_id.clone())
                });
                let app_id = app_id
                    .filter(|value| !value.trim().is_empty())
                    .unwrap_or_else(|| {
                        title
                            .as_deref()
                            .map(str::trim)
                            .filter(|value| !value.is_empty())
                            .unwrap_or("Application")
                            .to_string()
                    });
                let title = title
                    .as_deref()
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .unwrap_or(&app_id);
                let focused = self
                    .seat
                    .get_keyboard()
                    .and_then(|keyboard| keyboard.current_focus())
                    .is_some_and(|focus| focus.id() == surface.id());

                Some(json!({
                    "id": id,
                    "title": title,
                    "app_id": app_id,
                    "is_focused": focused,
                    "is_minimized": state.is_some_and(|state| state.minimized),
                    "is_maximized": state.is_some_and(|state| {
                        state.restore_geometry.is_some()
                            && state.fullscreen_restore_geometry.is_none()
                    }),
                    "is_fullscreen": state.is_some_and(|state| state.fullscreen_restore_geometry.is_some()),
                    "is_switcher_active": self.alt_tab_active,
                    "is_switcher_selected": self.alt_tab_active
                        && self.alt_tab_candidates.get(self.alt_tab_index) == Some(id),
                }))
            })
            .collect()
    }

    fn foreign_window_snapshot(&self, id: u64) -> Option<(String, String, Vec<u8>)> {
        let window = self
            .nested_windows()
            .into_iter()
            .find(|window| window.get("id").and_then(Value::as_u64) == Some(id))?;
        let title = window.get("title")?.as_str()?.to_string();
        let app_id = window.get("app_id")?.as_str()?.to_string();
        Some((
            title,
            app_id,
            foreign_toplevel_state_bytes(
                window
                    .get("is_maximized")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                window
                    .get("is_minimized")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                window
                    .get("is_focused")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                window
                    .get("is_fullscreen")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            ),
        ))
    }

    fn announce_foreign_toplevel(&mut self, manager: &ZwlrForeignToplevelManagerV1, id: u64) {
        let Some((title, app_id, states)) = self.foreign_window_snapshot(id) else {
            return;
        };
        let Some(client) = manager.client() else {
            return;
        };
        let Ok(handle) = client.create_resource::<ZwlrForeignToplevelHandleV1, u64, FloworkState>(
            &self.display_handle,
            manager.version(),
            id,
        ) else {
            warn!("Could not create foreign-toplevel handle for window {id}.");
            return;
        };
        manager.toplevel(&handle);
        handle.title(title);
        handle.app_id(app_id);
        handle.state(states);
        handle.done();
        self.foreign_toplevel_handles
            .entry(id)
            .or_default()
            .push(handle);
    }

    fn publish_foreign_toplevel_state(&self, id: u64) {
        let Some((title, app_id, states)) = self.foreign_window_snapshot(id) else {
            return;
        };
        if let Some(handles) = self.foreign_toplevel_handles.get(&id) {
            for handle in handles {
                handle.title(title.clone());
                handle.app_id(app_id.clone());
                handle.state(states.clone());
                handle.done();
            }
        }
    }

    fn publish_all_foreign_toplevel_states(&self) {
        let ids = self
            .foreign_toplevel_handles
            .keys()
            .copied()
            .collect::<Vec<_>>();
        for id in ids {
            self.publish_foreign_toplevel_state(id);
        }
    }

    fn close_foreign_toplevel(&mut self, id: u64) {
        if let Some(handles) = self.foreign_toplevel_handles.remove(&id) {
            for handle in handles {
                handle.closed();
            }
        }
    }

    fn handle_nested_window_action(&mut self, action: &str, raw_id: &str) -> Result<(), String> {
        if raw_id.is_empty() || !raw_id.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err("Invalid nested window id.".to_string());
        }
        let id = raw_id
            .parse::<u64>()
            .map_err(|error| format!("Invalid nested window id: {error}"))?;
        let window = self
            .window_ids
            .iter()
            .find(|(window_id, _)| *window_id == id)
            .map(|(_, window)| window.clone())
            .ok_or_else(|| "Application window is no longer open.".to_string())?;

        match action {
            "focus" => {
                let surface = window
                    .wl_surface()
                    .map(|surface| surface.into_owned())
                    .ok_or_else(|| "Application surface is no longer open.".to_string())?;
                let location = self
                    .space
                    .element_location(&window)
                    .or_else(|| {
                        self.window_states
                            .get(&id)
                            .and_then(|state| state.minimized_location)
                    })
                    .unwrap_or_else(|| self.new_window_location());
                self.space.map_element(window, location, true);
                if let Some(state) = self.window_states.get_mut(&id) {
                    state.minimized = false;
                    state.minimized_location = None;
                }
                self.raise_header_shell_window();
                let keyboard = self
                    .seat
                    .get_keyboard()
                    .ok_or_else(|| "Nested keyboard is unavailable.".to_string())?;
                keyboard.set_focus(
                    self,
                    Some(surface),
                    smithay::utils::SERIAL_COUNTER.next_serial(),
                );
                self.refresh_pointer_focus();
                self.publish_foreign_toplevel_state(id);
                Ok(())
            }
            "minimize" => {
                let location = self
                    .space
                    .element_location(&window)
                    .ok_or_else(|| "Application window is already minimized.".to_string())?;
                self.space.unmap_elem(&window);
                if let Some(state) = self.window_states.get_mut(&id) {
                    state.minimized = true;
                    state.minimized_location = Some(location);
                }
                self.restore_keyboard_focus();
                self.refresh_pointer_focus();
                self.publish_foreign_toplevel_state(id);
                Ok(())
            }
            "toggle-maximize" | "maximize" | "unmaximize" => {
                if self
                    .window_states
                    .get(&id)
                    .is_some_and(|state| state.fullscreen_restore_geometry.is_some())
                {
                    return Ok(());
                }
                let work_area = self
                    .space
                    .output_geometry(&self.output)
                    .map(application_work_area)
                    .ok_or_else(|| "The compositor output has no usable work area.".to_string())?;
                let restore_geometry = self
                    .window_states
                    .get(&id)
                    .and_then(|state| state.restore_geometry);
                let should_maximize = match action {
                    "maximize" => true,
                    "unmaximize" => false,
                    _ => restore_geometry.is_none(),
                };

                if !should_maximize {
                    let Some(geometry) = restore_geometry else {
                        return Ok(());
                    };
                    if let Some(toplevel) = window.toplevel() {
                        toplevel.with_pending_state(|pending| {
                            pending.states.unset(xdg_toplevel::State::Maximized);
                            pending.size = Some(geometry.size);
                            pending.bounds = None;
                        });
                        toplevel.send_configure();
                    }
                    #[cfg(feature = "xwayland-compat")]
                    if window.toplevel().is_none() {
                        let x11_surface = window
                            .x11_surface()
                            .ok_or_else(|| "Application window is no longer open.".to_string())?;
                        x11_surface
                            .set_maximized(false)
                            .map_err(|error| format!("Could not restore X11 window: {error}"))?;
                        x11_surface.configure(Some(geometry)).map_err(|error| {
                            format!("Could not resize restored X11 window: {error}")
                        })?;
                    }
                    #[cfg(not(feature = "xwayland-compat"))]
                    if window.toplevel().is_none() {
                        return Err("Application window is no longer open.".to_string());
                    }
                    self.space.map_element(window, geometry.loc, true);
                    if let Some(state) = self.window_states.get_mut(&id) {
                        state.restore_geometry = None;
                    }
                } else {
                    if restore_geometry.is_some() {
                        return Ok(());
                    }
                    let location = self
                        .space
                        .element_location(&window)
                        .ok_or_else(|| "Application window is minimized.".to_string())?;
                    let geometry = Rectangle::new(location, window.geometry().size);
                    if let Some(toplevel) = window.toplevel() {
                        toplevel.with_pending_state(|pending| {
                            pending.states.set(xdg_toplevel::State::Maximized);
                            pending.size = Some(work_area.size);
                            pending.bounds = Some(work_area.size);
                        });
                        toplevel.send_configure();
                    }
                    #[cfg(feature = "xwayland-compat")]
                    if window.toplevel().is_none() {
                        let x11_surface = window
                            .x11_surface()
                            .ok_or_else(|| "Application window is no longer open.".to_string())?;
                        x11_surface
                            .set_maximized(true)
                            .map_err(|error| format!("Could not maximize X11 window: {error}"))?;
                        x11_surface
                            .configure(Some(Rectangle::new(work_area.loc, work_area.size)))
                            .map_err(|error| {
                                format!("Could not resize maximized X11 window: {error}")
                            })?;
                    }
                    #[cfg(not(feature = "xwayland-compat"))]
                    if window.toplevel().is_none() {
                        return Err("Application window is no longer open.".to_string());
                    }
                    self.space.map_element(window, work_area.loc, true);
                    if let Some(state) = self.window_states.get_mut(&id) {
                        state.restore_geometry = Some(geometry);
                    }
                }
                self.raise_header_shell_window();
                self.refresh_pointer_focus();
                self.publish_foreign_toplevel_state(id);
                Ok(())
            }
            "fullscreen" | "unfullscreen" | "toggle-fullscreen" => {
                let is_fullscreen = self
                    .window_states
                    .get(&id)
                    .is_some_and(|state| state.fullscreen_restore_geometry.is_some());
                let should_fullscreen = match action {
                    "fullscreen" => true,
                    "unfullscreen" => false,
                    _ => !is_fullscreen,
                };
                if is_fullscreen == should_fullscreen {
                    return Ok(());
                }
                let output_geometry = self
                    .space
                    .output_geometry(&self.output)
                    .ok_or_else(|| "The compositor output has no geometry.".to_string())?;
                if should_fullscreen {
                    let location = self
                        .space
                        .element_location(&window)
                        .ok_or_else(|| "Application window is minimized.".to_string())?;
                    let restore_geometry = Rectangle::new(location, window.geometry().size);
                    let Some(toplevel) = window.toplevel() else {
                        return Err(
                            "Fullscreen is supported only for Wayland toplevels.".to_string()
                        );
                    };
                    toplevel.with_pending_state(|pending| {
                        pending.states.set(xdg_toplevel::State::Fullscreen);
                        pending.states.unset(xdg_toplevel::State::Maximized);
                        pending.size = Some(output_geometry.size);
                        pending.bounds = None;
                    });
                    toplevel.send_configure();
                    self.space.map_element(window, output_geometry.loc, true);
                    if let Some(state) = self.window_states.get_mut(&id) {
                        state.fullscreen_restore_geometry = Some(restore_geometry);
                    }
                } else {
                    let Some(restore_geometry) = self
                        .window_states
                        .get(&id)
                        .and_then(|state| state.fullscreen_restore_geometry)
                    else {
                        return Ok(());
                    };
                    let Some(toplevel) = window.toplevel() else {
                        return Err(
                            "Fullscreen is supported only for Wayland toplevels.".to_string()
                        );
                    };
                    let was_maximized = self
                        .window_states
                        .get(&id)
                        .is_some_and(|state| state.restore_geometry.is_some());
                    toplevel.with_pending_state(|pending| {
                        pending.states.unset(xdg_toplevel::State::Fullscreen);
                        if was_maximized {
                            let work_area = application_work_area(output_geometry);
                            pending.states.set(xdg_toplevel::State::Maximized);
                            pending.size = Some(work_area.size);
                            pending.bounds = Some(work_area.size);
                        } else {
                            pending.size = Some(restore_geometry.size);
                            pending.bounds = None;
                        }
                    });
                    toplevel.send_configure();
                    let location = if was_maximized {
                        application_work_area(output_geometry).loc
                    } else {
                        restore_geometry.loc
                    };
                    self.space.map_element(window, location, true);
                    if let Some(state) = self.window_states.get_mut(&id) {
                        state.fullscreen_restore_geometry = None;
                    }
                }
                self.raise_header_shell_window();
                self.refresh_pointer_focus();
                self.publish_foreign_toplevel_state(id);
                Ok(())
            }
            "close" => {
                if let Some(toplevel) = window.toplevel() {
                    toplevel.send_close();
                    return Ok(());
                }
                #[cfg(feature = "xwayland-compat")]
                if let Some(x11_surface) = window.x11_surface() {
                    return x11_surface
                        .close()
                        .map_err(|error| format!("Could not close X11 window: {error}"));
                }
                Err("Application window is no longer open.".to_string())
            }
            _ => Err("Unsupported nested window action.".to_string()),
        }
    }

    fn handle_nested_ipc_request(&mut self, request: &str) -> Value {
        match parse_nested_ipc_request(request) {
            NestedIpcRequest::List => {
                self.publish_all_foreign_toplevel_states();
                json!({
                    "ok": true,
                    "windows": self.nested_windows(),
                })
            }
            NestedIpcRequest::Focus(id) => match self.handle_nested_window_action("focus", id) {
                Ok(()) => json!({"ok": true}),
                Err(error) => json!({"ok": false, "error": error}),
            },
            NestedIpcRequest::Minimize(id) => {
                match self.handle_nested_window_action("minimize", id) {
                    Ok(()) => json!({"ok": true}),
                    Err(error) => json!({"ok": false, "error": error}),
                }
            }
            NestedIpcRequest::ToggleMaximize(id) => {
                match self.handle_nested_window_action("toggle-maximize", id) {
                    Ok(()) => json!({"ok": true}),
                    Err(error) => json!({"ok": false, "error": error}),
                }
            }
            NestedIpcRequest::ToggleFullscreen(id) => {
                match self.handle_nested_window_action("toggle-fullscreen", id) {
                    Ok(()) => json!({"ok": true}),
                    Err(error) => json!({"ok": false, "error": error}),
                }
            }
            NestedIpcRequest::Close(id) => match self.handle_nested_window_action("close", id) {
                Ok(()) => json!({"ok": true}),
                Err(error) => json!({"ok": false, "error": error}),
            },
            NestedIpcRequest::Logout => {
                if let Ok(runtime_dir) = std::env::var("XDG_RUNTIME_DIR") {
                    let marker = PathBuf::from(runtime_dir).join("flowork-session.restart");
                    let _ = fs::write(&marker, b"logout\n");
                }
                self.exit_requested = true;
                json!({"ok": true})
            }
            NestedIpcRequest::Restart => {
                if let Ok(runtime_dir) = std::env::var("XDG_RUNTIME_DIR") {
                    let marker = PathBuf::from(runtime_dir).join("flowork-session.restart");
                    match fs::write(&marker, b"restart\n") {
                        Ok(()) => {
                            self.exit_requested = true;
                            json!({"ok": true})
                        }
                        Err(error) => json!({
                            "ok": false,
                            "error": format!("Could not record compositor restart: {error}")
                        }),
                    }
                } else {
                    json!({
                        "ok": false,
                        "error": "XDG_RUNTIME_DIR is required for compositor restart."
                    })
                }
            }
            NestedIpcRequest::Capture => {
                if self.pending_screenshot.is_some() {
                    return json!({"ok": false, "error": "A screenshot is already pending."});
                }
                let Some(runtime_dir) = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from)
                else {
                    return json!({
                        "ok": false,
                        "error": "XDG_RUNTIME_DIR is required for screenshot capture."
                    });
                };
                let stamp = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|duration| duration.as_millis())
                    .unwrap_or_default();
                let path = runtime_dir.join(format!(
                    "flowork-screenshot-{}-{stamp}.png",
                    std::process::id()
                ));
                self.pending_screenshot = Some(path.clone());
                #[cfg(all(feature = "drm", feature = "nested-winit"))]
                if let GraphicsBackend::Drm(backend) = &mut self.backend {
                    backend.output.reset_buffers();
                }
                #[cfg(all(feature = "drm", not(feature = "nested-winit")))]
                {
                    let GraphicsBackend::Drm(backend) = &mut self.backend;
                    backend.output.reset_buffers();
                }
                json!({"ok": true, "path": path})
            }
            NestedIpcRequest::HeaderMenu(open) => match self.set_header_menu_open(open) {
                Ok(()) => json!({"ok": true}),
                Err(error) => json!({"ok": false, "error": error}),
            },
            NestedIpcRequest::Invalid => {
                json!({"ok": false, "error": "Invalid nested IPC request."})
            }
        }
    }

    fn set_header_menu_open(&mut self, open: bool) -> Result<(), String> {
        if open {
            if !self.raise_header_shell_window() {
                return Err("Flowork header surface is not mapped.".to_string());
            }
        }
        self.header_menu_open = open;
        self.refresh_pointer_focus();
        Ok(())
    }

    fn raise_header_shell_window(&mut self) -> bool {
        let Some(header) = self
            .space
            .elements()
            .find(|window| self.is_header_shell_window(window))
            .cloned()
        else {
            return false;
        };
        self.space.raise_element(&header, true);
        true
    }

    fn new_window_location(&self) -> Point<i32, Logical> {
        self.space
            .output_geometry(&self.output)
            .map(application_work_area)
            .map(|work_area| {
                let size = (
                    work_area.size.w.saturating_mul(4) / 5,
                    work_area.size.h.saturating_mul(4) / 5,
                )
                    .into();
                centered_window_location(work_area, size)
            })
            .unwrap_or((0, TOP_PANEL_HEIGHT).into())
    }

    fn remember_input_serial(&mut self, serial: Serial, focus: Option<WlSurface>) {
        if let Some(focus) = focus {
            self.input_serials.push_back((serial, focus));
            if self.input_serials.len() > 128 {
                let _ = self.input_serials.pop_front();
            }
        }
    }

    fn launch_mrflow_cli(&self) {
        let mut command = Command::new("alacritty");
        command.args([
            "--class",
            "mrflow-agent,mrflow-agent",
            "--hold",
            "-T",
            "MrFlow",
            "-e",
            "mrflow",
        ]);
        configure_nested_wayland_client(&mut command, &self.wayland_display);
        match command.spawn() {
            Ok(child) => info!("Started MrFlow CLI terminal pid={}", child.id()),
            Err(error) => warn!("Could not launch MrFlow CLI terminal: {error}"),
        }
    }

    fn has_input_serial_from_client(&self, serial: Serial, surface: &WlSurface) -> bool {
        self.input_serials
            .iter()
            .rev()
            .find(|(candidate, _)| *candidate == serial)
            .is_some_and(|(_, focus)| focus.same_client_as(&surface.id()))
    }

    fn popup_geometry(
        &self,
        surface: &PopupSurface,
        positioner: PositionerState,
    ) -> Option<Rectangle<i32, Logical>> {
        let popup = PopupKind::Xdg(surface.clone());
        let root_surface = find_popup_root_surface(&popup).ok()?;
        let parent_surface = surface.get_parent_surface()?;
        let window = self
            .space
            .elements()
            .find(|window| window.wl_surface().as_deref() == Some(&root_surface))?;
        let window_location = self.space.element_location(window)?;
        let parent_offset = if parent_surface == root_surface {
            Point::from((0, 0))
        } else {
            let parent_popup = self.popup_manager.find_popup(&parent_surface)?;
            get_popup_toplevel_coords(&parent_popup)
        };
        let parent_geometry_location = window_location + parent_offset;
        let work_area = application_work_area(self.space.output_geometry(&self.output)?);
        let output_bounds =
            Rectangle::new(work_area.loc - parent_geometry_location, work_area.size);

        Some(positioner.get_unconstrained_geometry(output_bounds))
    }
    fn surface_under(&self, location: Point<f64, Logical>) -> Option<SurfaceUnder> {
        let output_geometry = self.space.output_geometry(&self.output)?;
        let output_location = location - output_geometry.loc.to_f64();
        let layer_map = layer_map_for_output(&self.output);
        for layer in [Layer::Overlay, Layer::Top] {
            if let Some(layer_surface) = layer_map.layer_under(layer, output_location) {
                if let Some(geometry) = layer_map.layer_geometry(layer_surface) {
                    let bbox = layer_surface.bbox();
                    let render_location = geometry.loc - bbox.loc;
                    if let Some((surface, surface_location)) = layer_surface.surface_under(
                        output_location - render_location.to_f64(),
                        WindowSurfaceType::ALL,
                    ) {
                        return Some(SurfaceUnder {
                            window: None,
                            surface,
                            location: surface_location + render_location + output_geometry.loc,
                            keyboard_interactive: layer_surface.can_receive_keyboard_focus(),
                        });
                    }
                }
            }
        }

        if let Some(hit) = self.space.elements().rev().find_map(|window| {
            let window_location = self.space.element_location(window)?;
            let render_location = window_location - window.geometry().loc;
            if self.is_header_shell_window(window) {
                let input_height = header_input_height(self.header_menu_open);
                if location.y - f64::from(render_location.y) >= input_height {
                    return None;
                }
            }
            let mut bounding_box = window.bbox_with_popups();
            bounding_box.loc += render_location;
            if !bounding_box.to_f64().contains(location) {
                return None;
            }

            window
                .surface_under(location - render_location.to_f64(), WindowSurfaceType::ALL)
                .map(|(surface, surface_location)| SurfaceUnder {
                    window: Some(window.clone()),
                    surface,
                    location: surface_location + render_location,
                    keyboard_interactive: true,
                })
        }) {
            return Some(hit);
        }

        for layer in [Layer::Bottom, Layer::Background] {
            if let Some(layer_surface) = layer_map.layer_under(layer, output_location) {
                if let Some(geometry) = layer_map.layer_geometry(layer_surface) {
                    let bbox = layer_surface.bbox();
                    let render_location = geometry.loc - bbox.loc;
                    if let Some((surface, surface_location)) = layer_surface.surface_under(
                        output_location - render_location.to_f64(),
                        WindowSurfaceType::ALL,
                    ) {
                        return Some(SurfaceUnder {
                            window: None,
                            surface,
                            location: surface_location + render_location + output_geometry.loc,
                            keyboard_interactive: layer_surface.can_receive_keyboard_focus(),
                        });
                    }
                }
            }
        }
        None
    }

    fn refresh_pointer_focus(&mut self) {
        let location = self.pointer.current_location();
        let under = self
            .surface_under(location)
            .map(|hit| (hit.surface, hit.location.to_f64()));
        let focus_changed = match (&under, self.pointer.current_focus()) {
            (Some((surface, _)), Some(focus)) => surface != &focus,
            (Some(_), None) | (None, Some(_)) => true,
            (None, None) => false,
        };
        if focus_changed {
            let pointer = self.pointer.clone();
            let serial = smithay::utils::SERIAL_COUNTER.next_serial();
            let time = self.last_pointer_motion_time;
            pointer.motion(
                self,
                under,
                &MotionEvent {
                    location,
                    serial,
                    time,
                },
            );
            pointer.frame(self);
        }
    }

    fn handle_input<B: InputBackend>(&mut self, event: InputEvent<B>) {
        match event {
            InputEvent::Keyboard { event } => {
                let keyboard = self
                    .seat
                    .get_keyboard()
                    .expect("nested seat keyboard was initialized");
                let serial = smithay::utils::SERIAL_COUNTER.next_serial();
                let key_code = event.key_code();
                let key_state = event.state();
                let time = Event::time_msec(&event);
                let keyboard_focus_active = keyboard.current_focus().is_some();
                let _ = keyboard.input(
                    self,
                    key_code,
                    key_state,
                    serial,
                    time,
                    |state, modifiers, key| {
                        let raw_sym = key.raw_latin_sym_or_raw_current_sym();
                        let is_alt_tab = raw_sym == Some(Keysym::from(keysyms::KEY_Tab))
                            && modifiers.alt
                            && key_state == BackendKeyState::Pressed;
                        let is_alt_release = key_state == BackendKeyState::Released
                            && (raw_sym == Some(Keysym::from(keysyms::KEY_Alt_L))
                                || raw_sym == Some(Keysym::from(keysyms::KEY_Alt_R)));
                        if is_alt_tab {
                            state.cycle_focus_mru(modifiers.shift);
                            return FilterResult::Intercept(());
                        }
                        if is_alt_release && state.alt_tab_active {
                            state.finish_alt_tab_cycle();
                        }
                        let is_shortcut_press = key_state == BackendKeyState::Pressed
                            && is_mrflow_cli_shortcut(
                                raw_sym,
                                modifiers.ctrl,
                            );
                        if state.mrflow_shortcut_key_held || is_shortcut_press {
                            if key_state == BackendKeyState::Pressed
                                && !state.mrflow_shortcut_key_held
                            {
                                state.mrflow_shortcut_key_held = true;
                                state.launch_mrflow_cli();
                            } else if key_state == BackendKeyState::Released {
                                state.mrflow_shortcut_key_held = false;
                            }
                            FilterResult::Intercept(())
                        } else {
                            if !state.keyboard_input_logged
                                && key_state == BackendKeyState::Pressed
                                && keyboard_focus_active
                            {
                                state.keyboard_input_logged = true;
                                info!(
                                    "Libinput delivered keyboard input while a Wayland surface had keyboard focus (key_code={key_code:?})."
                                );
                            }
                            if key_state == BackendKeyState::Pressed {
                                state.remember_input_serial(serial, keyboard.current_focus());
                            }
                            FilterResult::Forward::<()>
                        }
                    },
                );
            }
            InputEvent::PointerMotion { event } => {
                let time = Event::time_msec(&event);
                self.last_pointer_motion_time = time;
                if !self.pointer_motion_logged {
                    info!("Libinput delivered pointer motion to the compositor.");
                    self.pointer_motion_logged = true;
                }
                let Some(output_geometry) = self.space.output_geometry(&self.output) else {
                    return;
                };
                let current = self.pointer.current_location();
                let delta = event.delta();
                let location = clamp_pointer_location(current, delta, output_geometry);
                let under = self
                    .surface_under(location)
                    .map(|hit| (hit.surface, hit.location.to_f64()));
                if under.is_some() && !self.pointer_hit_test_logged {
                    info!(
                        "Pointer hit-test found a surface after shell mapping at ({:.1}, {:.1}).",
                        location.x, location.y
                    );
                    self.pointer_hit_test_logged = true;
                }
                let pointer = self.pointer.clone();
                pointer.motion(
                    self,
                    under,
                    &MotionEvent {
                        location,
                        serial: smithay::utils::SERIAL_COUNTER.next_serial(),
                        time,
                    },
                );
                pointer.frame(self);
            }
            InputEvent::PointerMotionAbsolute { event } => {
                let time = Event::time_msec(&event);
                self.last_pointer_motion_time = time;
                if !self.pointer_motion_logged {
                    info!("Libinput delivered absolute pointer motion to the compositor.");
                    self.pointer_motion_logged = true;
                }
                let Some(output_geometry) = self.space.output_geometry(&self.output) else {
                    return;
                };
                let location =
                    event.position_transformed(output_geometry.size) + output_geometry.loc.to_f64();
                let under = self
                    .surface_under(location)
                    .map(|hit| (hit.surface, hit.location.to_f64()));
                if under.is_some() && !self.pointer_hit_test_logged {
                    info!(
                        "Pointer hit-test found a surface after shell mapping at ({:.1}, {:.1}).",
                        location.x, location.y
                    );
                    self.pointer_hit_test_logged = true;
                }
                let pointer = self.pointer.clone();
                pointer.motion(
                    self,
                    under,
                    &MotionEvent {
                        location,
                        serial: smithay::utils::SERIAL_COUNTER.next_serial(),
                        time,
                    },
                );
                pointer.frame(self);
            }
            InputEvent::PointerButton { event } => {
                let location = self.pointer.current_location();
                let time = Event::time_msec(&event);
                self.last_pointer_motion_time = time;
                let under = self.surface_under(location);
                let hit_surface = under.as_ref().map(|hit| hit.surface.clone());
                let hit_popup = under.as_ref().is_some_and(|hit| {
                    let surface = &hit.surface;
                    self.popup_manager.find_popup(surface).is_some()
                });
                let pointer = self.pointer.clone();
                let current_focus = pointer.current_focus();
                let focus_matches = match (&hit_surface, &current_focus) {
                    (Some(hit), Some(focus)) => hit == focus,
                    (None, None) => true,
                    _ => false,
                };
                if !focus_matches {
                    let motion_under = under
                        .as_ref()
                        .map(|hit| (hit.surface.clone(), hit.location.to_f64()));
                    let motion_serial = smithay::utils::SERIAL_COUNTER.next_serial();
                    pointer.motion(
                        self,
                        motion_under,
                        &MotionEvent {
                            location,
                            serial: motion_serial,
                            time,
                        },
                    );
                    pointer.frame(self);
                }
                info!(
                    "Pointer button: code={}, state={:?}, loc=({:.1}, {:.1}), hit_test={}, hit_popup={}, focus={}, target_matched={}",
                    event.button_code(),
                    event.state(),
                    location.x,
                    location.y,
                    hit_surface.is_some(),
                    hit_popup,
                    pointer.current_focus().is_some(),
                    focus_matches
                );
                let mut keyboard_focus = None;
                if event.state() == BackendButtonState::Pressed {
                    if let Some(hit) = &under {
                        if let Some(window) = &hit.window {
                            self.space.raise_element(window, true);
                            self.raise_header_shell_window();
                            keyboard_focus =
                                window.wl_surface().map(|surface| surface.into_owned());
                        } else if hit.keyboard_interactive {
                            keyboard_focus = Some(hit.surface.clone());
                        }
                    }
                }

                let button_serial = smithay::utils::SERIAL_COUNTER.next_serial();
                self.remember_input_serial(button_serial, pointer.current_focus());
                let state = wl_pointer::ButtonState::from(event.state());
                pointer.button(
                    self,
                    &ButtonEvent {
                        button: event.button_code(),
                        state: state
                            .try_into()
                            .expect("valid Wayland pointer button state"),
                        serial: button_serial,
                        time,
                    },
                );
                pointer.frame(self);
                if event.state() == BackendButtonState::Pressed {
                    if let (Some(keyboard), Some(keyboard_focus)) =
                        (self.seat.get_keyboard(), keyboard_focus)
                    {
                        let kb_serial = smithay::utils::SERIAL_COUNTER.next_serial();
                        keyboard.set_focus(self, Some(keyboard_focus), kb_serial);
                    }
                }
            }
            InputEvent::PointerAxis { event } => {
                let source = event.source();
                let horizontal_v120 = event.amount_v120(Axis::Horizontal);
                let vertical_v120 = event.amount_v120(Axis::Vertical);
                let horizontal = event
                    .amount(Axis::Horizontal)
                    .unwrap_or_else(|| horizontal_v120.unwrap_or(0.0) * 15.0 / 120.0);
                let vertical = event
                    .amount(Axis::Vertical)
                    .unwrap_or_else(|| vertical_v120.unwrap_or(0.0) * 15.0 / 120.0);
                info!(
                    "Pointer axis: source={source:?}, horizontal={horizontal:.2} (v120={horizontal_v120:?}), vertical={vertical:.2} (v120={vertical_v120:?})"
                );
                let mut frame = AxisFrame::new(Event::time_msec(&event)).source(source);
                if horizontal != 0.0 {
                    frame = frame
                        .relative_direction(
                            Axis::Horizontal,
                            event.relative_direction(Axis::Horizontal),
                        )
                        .value(Axis::Horizontal, horizontal);
                    if let Some(discrete) = horizontal_v120 {
                        frame = frame.v120(Axis::Horizontal, discrete as i32);
                    }
                }
                if vertical != 0.0 {
                    frame = frame
                        .relative_direction(
                            Axis::Vertical,
                            event.relative_direction(Axis::Vertical),
                        )
                        .value(Axis::Vertical, vertical);
                    if let Some(discrete) = vertical_v120 {
                        frame = frame.v120(Axis::Vertical, discrete as i32);
                    }
                }
                if event.source() == AxisSource::Finger {
                    if event.amount(Axis::Horizontal) == Some(0.0) {
                        frame = frame.stop(Axis::Horizontal);
                    }
                    if event.amount(Axis::Vertical) == Some(0.0) {
                        frame = frame.stop(Axis::Vertical);
                    }
                }
                let pointer = self.pointer.clone();
                pointer.axis(self, frame);
                pointer.frame(self);
            }
            _ => {}
        }
    }
}

fn is_mrflow_cli_shortcut(key: Option<Keysym>, ctrl_pressed: bool) -> bool {
    ctrl_pressed
        && key.is_some_and(|key| {
            key == Keysym::from(keysyms::KEY_m) || key == Keysym::from(keysyms::KEY_M)
        })
}

impl BufferHandler for FloworkState {
    fn buffer_destroyed(&mut self, _buffer: &WlBuffer) {}
}

impl DmabufHandler for FloworkState {
    fn dmabuf_state(&mut self) -> &mut DmabufState {
        &mut self.dmabuf_state
    }

    fn dmabuf_imported(
        &mut self,
        _global: &DmabufGlobal,
        dmabuf: Dmabuf,
        notifier: ImportNotifier,
    ) {
        match self.backend.renderer().import_dmabuf(&dmabuf, None) {
            Ok(_) => {
                if let Err(error) = notifier.successful::<Self>() {
                    warn!("Could not confirm dmabuf import: {error}");
                }
            }
            Err(error) => {
                warn!("Could not import dmabuf: {error}");
                notifier.failed();
            }
        }
    }
}

impl CompositorHandler for FloworkState {
    fn compositor_state(&mut self) -> &mut CompositorState {
        &mut self.compositor_state
    }

    fn client_compositor_state<'a>(&self, client: &'a Client) -> &'a CompositorClientState {
        #[cfg(feature = "xwayland-compat")]
        {
            if let Some(state) = client.get_data::<WaylandClientState>() {
                &state.compositor_state
            } else {
                &client
                    .get_data::<XWaylandClientData>()
                    .expect("client was not initialized as a Wayland or XWayland client")
                    .compositor_state
            }
        }
        #[cfg(not(feature = "xwayland-compat"))]
        {
            &client
                .get_data::<WaylandClientState>()
                .expect("client was not initialized as a Wayland client")
                .compositor_state
        }
    }

    fn commit(&mut self, surface: &WlSurface) {
        on_commit_buffer_handler::<Self>(surface);
        self.popup_manager.commit(surface);
        let layer = self
            .layer_shell_state
            .layer_surfaces()
            .find(|layer| layer.wl_surface() == surface);
        if layer.is_some() {
            let mut layer_map = layer_map_for_output(&self.output);
            if layer_map
                .layer_for_surface(surface, WindowSurfaceType::TOPLEVEL)
                .is_some()
            {
                layer_map.arrange();
                for layer in layer_map.layers() {
                    layer.layer_surface().send_pending_configure();
                }
            }
            drop(layer_map);
        }

        let window = self
            .space
            .elements()
            .find(|window| window.wl_surface().as_deref() == Some(surface))
            .cloned();
        let window_committed = window.is_some();
        if let Some(window) = window {
            window.on_commit();
            let window_id = self.window_ids.iter().find_map(|(id, managed)| {
                (managed.wl_surface().as_deref() == Some(surface)).then_some(*id)
            });
            if let Some(window_id) = window_id {
                self.publish_foreign_toplevel_state(window_id);
            }
            if let Some(toplevel) = window.toplevel() {
                if !toplevel.is_initial_configure_sent() {
                    if !self.is_shell_window(&window) {
                        let (min_size, max_size) = toplevel_size_hints(surface);
                        toplevel.with_pending_state(|state| {
                            if !state.states.contains(xdg_toplevel::State::Maximized) {
                                if let Some(size) = state.size {
                                    state.size = Some(constrain_window_size(
                                        (size.w, size.h),
                                        min_size,
                                        max_size,
                                    ));
                                }
                            }
                        });
                    }
                    toplevel.send_configure();
                }
            }
        }
        if window_committed {
            self.refresh_pointer_focus();
        }
    }
}

impl OutputHandler for FloworkState {}

impl ShmHandler for FloworkState {
    fn shm_state(&self) -> &ShmState {
        &self.shm_state
    }
}

impl GlobalDispatch<ZwlrScreencopyManagerV1, (), FloworkState> for FloworkState {
    fn bind(
        _state: &mut FloworkState,
        _display: &DisplayHandle,
        _client: &Client,
        resource: New<ZwlrScreencopyManagerV1>,
        _global_data: &(),
        data_init: &mut DataInit<'_, FloworkState>,
    ) {
        data_init.init(resource, ());
    }
}

impl Dispatch<ZwlrScreencopyManagerV1, (), FloworkState> for FloworkState {
    fn request(
        state: &mut FloworkState,
        _client: &Client,
        _manager: &ZwlrScreencopyManagerV1,
        request: zwlr_screencopy_manager_v1::Request,
        _data: &(),
        _display: &DisplayHandle,
        data_init: &mut DataInit<'_, FloworkState>,
    ) {
        match request {
            zwlr_screencopy_manager_v1::Request::CaptureOutput {
                frame,
                overlay_cursor,
                output: _,
            } => init_screencopy_frame(state, data_init, frame, None, overlay_cursor != 0),
            zwlr_screencopy_manager_v1::Request::CaptureOutputRegion {
                frame,
                overlay_cursor,
                x,
                y,
                width,
                height,
                output: _,
            } => init_screencopy_frame(
                state,
                data_init,
                frame,
                Some((x, y, width, height)),
                overlay_cursor != 0,
            ),
            zwlr_screencopy_manager_v1::Request::Destroy => {}
            _ => {}
        }
    }
}

impl Dispatch<ZwlrScreencopyFrameV1, ScreencopyFrameData, FloworkState> for FloworkState {
    fn request(
        state: &mut FloworkState,
        _client: &Client,
        frame: &ZwlrScreencopyFrameV1,
        request: zwlr_screencopy_frame_v1::Request,
        data: &ScreencopyFrameData,
        _display: &DisplayHandle,
        _data_init: &mut DataInit<'_, FloworkState>,
    ) {
        let (buffer, with_damage) = match request {
            zwlr_screencopy_frame_v1::Request::Copy { buffer } => (buffer, false),
            zwlr_screencopy_frame_v1::Request::CopyWithDamage { buffer } => (buffer, true),
            zwlr_screencopy_frame_v1::Request::Destroy => return,
            _ => return,
        };

        if data.copied.swap(true, Ordering::Relaxed) {
            frame.post_error(
                zwlr_screencopy_frame_v1::Error::AlreadyUsed,
                "A screencopy frame can only copy one buffer.",
            );
            return;
        }

        if data.include_cursor {
            warn!("Wayland screencopy with cursor overlay is not supported yet.");
            let _ = buffer.release();
            let _ = frame.send_event(zwlr_screencopy_frame_v1::Event::Failed);
            return;
        }

        let Some(region) = data.region else {
            let _ = buffer.release();
            let _ = frame.send_event(zwlr_screencopy_frame_v1::Event::Failed);
            return;
        };
        if !is_valid_screencopy_buffer(&buffer, region) {
            frame.post_error(
                zwlr_screencopy_frame_v1::Error::InvalidBuffer,
                "Screencopy requires a matching wl_shm ARGB8888 or XRGB8888 buffer.",
            );
            return;
        }

        state.pending_screencopies.push_back(PendingScreencopy {
            frame: frame.clone(),
            buffer,
            region,
            with_damage,
        });
    }
}

fn init_screencopy_frame(
    state: &FloworkState,
    data_init: &mut DataInit<'_, FloworkState>,
    frame: New<ZwlrScreencopyFrameV1>,
    requested_region: Option<(i32, i32, i32, i32)>,
    include_cursor: bool,
) {
    let output_size = state
        .output
        .current_mode()
        .map(|mode| Size::<i32, Buffer>::from((mode.size.w, mode.size.h)));
    let region = output_size.and_then(|size| {
        screencopy_region(
            size,
            state.output.current_scale().fractional_scale(),
            requested_region,
        )
    });
    let Some(region) = region else {
        let frame = data_init.init(
            frame,
            ScreencopyFrameData {
                region: None,
                include_cursor,
                copied: AtomicBool::new(false),
            },
        );
        let _ = frame.send_event(zwlr_screencopy_frame_v1::Event::Failed);
        return;
    };

    let frame = data_init.init(
        frame,
        ScreencopyFrameData {
            region: Some(region),
            include_cursor,
            copied: AtomicBool::new(false),
        },
    );
    let width = region.size.w as u32;
    let height = region.size.h as u32;
    let stride = width.saturating_mul(4);
    for format in [wl_shm::Format::Argb8888, wl_shm::Format::Xrgb8888] {
        let _ = frame.send_event(zwlr_screencopy_frame_v1::Event::Buffer {
            format: WEnum::Value(format),
            width,
            height,
            stride,
        });
    }
    let _ = frame.send_event(zwlr_screencopy_frame_v1::Event::BufferDone);
}

fn screencopy_region(
    output_size: Size<i32, Buffer>,
    scale: f64,
    requested: Option<(i32, i32, i32, i32)>,
) -> Option<Rectangle<i32, Buffer>> {
    if output_size.w <= 0 || output_size.h <= 0 || !scale.is_finite() || scale <= 0.0 {
        return None;
    }
    let (x, y, width, height) = requested.unwrap_or_else(|| {
        (
            0,
            0,
            (f64::from(output_size.w) / scale).ceil() as i32,
            (f64::from(output_size.h) / scale).ceil() as i32,
        )
    });
    if width <= 0 || height <= 0 {
        return None;
    }

    let logical_right = x.saturating_add(width);
    let logical_bottom = y.saturating_add(height);
    let left = x
        .max(0)
        .min((f64::from(output_size.w) / scale).ceil() as i32);
    let top = y
        .max(0)
        .min((f64::from(output_size.h) / scale).ceil() as i32);
    let right = logical_right
        .max(0)
        .min((f64::from(output_size.w) / scale).ceil() as i32);
    let bottom = logical_bottom
        .max(0)
        .min((f64::from(output_size.h) / scale).ceil() as i32);
    if right <= left || bottom <= top {
        return None;
    }

    let physical_left = (f64::from(left) * scale).floor() as i32;
    let physical_top = (f64::from(top) * scale).floor() as i32;
    let physical_right = (f64::from(right) * scale)
        .ceil()
        .min(f64::from(output_size.w)) as i32;
    let physical_bottom = (f64::from(bottom) * scale)
        .ceil()
        .min(f64::from(output_size.h)) as i32;
    if physical_right <= physical_left || physical_bottom <= physical_top {
        return None;
    }

    Some(Rectangle::new(
        (physical_left, physical_top).into(),
        (
            physical_right - physical_left,
            physical_bottom - physical_top,
        )
            .into(),
    ))
}

fn is_valid_screencopy_buffer(buffer: &WlBuffer, region: Rectangle<i32, Buffer>) -> bool {
    smithay::wayland::shm::with_buffer_contents(buffer, |_, len, data| {
        valid_screencopy_buffer_data(data, len, region)
    })
    .unwrap_or(false)
}

fn valid_screencopy_buffer_data(
    data: BufferData,
    len: usize,
    region: Rectangle<i32, Buffer>,
) -> bool {
    if data.width != region.size.w
        || data.height != region.size.h
        || data.width <= 0
        || data.height <= 0
        || data.stride < data.width.saturating_mul(4)
        || data.offset < 0
        || !matches!(
            data.format,
            wl_shm::Format::Argb8888 | wl_shm::Format::Xrgb8888
        )
    {
        return false;
    }
    let Some(last_row_offset) = usize::try_from(data.height - 1)
        .ok()
        .and_then(|rows| rows.checked_mul(data.stride as usize))
    else {
        return false;
    };
    usize::try_from(data.offset)
        .ok()
        .and_then(|offset| offset.checked_add(last_row_offset))
        .and_then(|offset| offset.checked_add((data.width as usize).saturating_mul(4)))
        .is_some_and(|required_len| required_len <= len)
}

impl SeatHandler for FloworkState {
    type KeyboardFocus = WlSurface;
    type PointerFocus = WlSurface;
    type TouchFocus = WlSurface;

    fn seat_state(&mut self) -> &mut SeatState<Self> {
        &mut self.seat_state
    }

    fn focus_changed(&mut self, seat: &Seat<Self>, focused: Option<&WlSurface>) {
        let client = focused.and_then(|surface| surface.client());
        set_data_device_focus(&self.display_handle, seat, client.clone());
        set_primary_focus(&self.display_handle, seat, client);
        if let Some(id) = focused.and_then(|surface| {
            self.window_ids
                .iter()
                .find(|(_, window)| {
                    window
                        .wl_surface()
                        .is_some_and(|managed_surface| managed_surface.as_ref() == surface)
                })
                .map(|(id, _)| *id)
        }) {
            self.focus_history.retain(|previous| *previous != id);
            self.focus_history.push_back(id);
        }
        self.publish_all_foreign_toplevel_states();
    }

    fn cursor_image(&mut self, _seat: &Seat<Self>, image: CursorImageStatus) {
        match &image {
            CursorImageStatus::Hidden => info!("Client requested a hidden pointer cursor."),
            CursorImageStatus::Named(icon) => {
                info!("Client requested named pointer cursor {icon:?}.")
            }
            CursorImageStatus::Surface(_) => {
                info!("Client supplied a Wayland pointer cursor surface.")
            }
        }
        self.cursor_image = image;
    }
}

impl SelectionHandler for FloworkState {
    type SelectionUserData = ();
}

impl PrimarySelectionHandler for FloworkState {
    fn primary_selection_state(&self) -> &PrimarySelectionState {
        &self.primary_selection_state
    }
}

impl DataDeviceHandler for FloworkState {
    fn data_device_state(&self) -> &DataDeviceState {
        &self.data_device_state
    }
}

impl WlrLayerShellHandler for FloworkState {
    fn shell_state(&mut self) -> &mut WlrLayerShellState {
        &mut self.layer_shell_state
    }

    fn new_layer_surface(
        &mut self,
        surface: smithay::wayland::shell::wlr_layer::LayerSurface,
        _output: Option<smithay::reexports::wayland_server::protocol::wl_output::WlOutput>,
        _layer: Layer,
        namespace: String,
    ) {
        let mapped_surface = LayerSurface::new(surface.clone(), namespace.clone());
        let mut layer_map = layer_map_for_output(&self.output);
        if let Err(error) = layer_map.map_layer(&mapped_surface) {
            warn!("Could not map layer surface {namespace:?}: {error}.");
            surface.send_close();
            return;
        }
        surface.send_configure();
        drop(layer_map);
        self.refresh_pointer_focus();
        info!("Mapped wlr layer-shell surface {namespace:?}.");
    }

    fn new_popup(
        &mut self,
        _parent: smithay::wayland::shell::wlr_layer::LayerSurface,
        surface: PopupSurface,
    ) {
        if let Err(error) = self
            .popup_manager
            .track_popup(PopupKind::Xdg(surface.clone()))
        {
            warn!("Could not track layer-shell xdg_popup: {error}");
            surface.send_popup_done();
            return;
        }

        if let Err(error) = surface.send_configure() {
            warn!("Could not configure layer-shell xdg_popup: {error}");
            surface.send_popup_done();
        }
        self.refresh_pointer_focus();
    }

    fn ack_configure(
        &mut self,
        surface: WlSurface,
        _configure: smithay::wayland::shell::wlr_layer::LayerSurfaceConfigure,
    ) {
        let layers = self.layer_shell_state.layer_surfaces().collect::<Vec<_>>();
        let mut layer_map = layer_map_for_output(&self.output);
        if layers.iter().any(|layer| layer.wl_surface() == &surface) {
            layer_map.arrange();
            for layer in layer_map.layers() {
                layer.layer_surface().send_pending_configure();
            }
        }
        drop(layer_map);
        self.refresh_pointer_focus();
    }

    fn layer_destroyed(&mut self, surface: smithay::wayland::shell::wlr_layer::LayerSurface) {
        let mut layer_map = layer_map_for_output(&self.output);
        let mapped_layer = layer_map
            .layer_for_surface(surface.wl_surface(), WindowSurfaceType::TOPLEVEL)
            .cloned();
        if let Some(layer) = mapped_layer {
            layer_map.unmap_layer(&layer);
        }
        drop(layer_map);
        self.refresh_pointer_focus();
    }
}

impl GlobalDispatch<ZwlrForeignToplevelManagerV1, (), FloworkState> for FloworkState {
    fn bind(
        state: &mut FloworkState,
        dh: &DisplayHandle,
        client: &Client,
        resource: New<ZwlrForeignToplevelManagerV1>,
        _global_data: &(),
        data_init: &mut DataInit<'_, FloworkState>,
    ) {
        let manager = data_init.init(resource, ());
        state.foreign_toplevel_managers.push(manager.clone());
        let ids = state
            .window_ids
            .iter()
            .filter(|(_, window)| !state.is_shell_window(window))
            .map(|(id, _)| *id)
            .collect::<Vec<_>>();
        for id in ids {
            let Some((title, app_id, states)) = state.foreign_window_snapshot(id) else {
                continue;
            };
            let Ok(handle) = client
                .create_resource::<ZwlrForeignToplevelHandleV1, u64, FloworkState>(
                    dh,
                    manager.version(),
                    id,
                )
            else {
                warn!("Could not create foreign-toplevel handle for window {id}.");
                continue;
            };
            manager.toplevel(&handle);
            handle.title(title);
            handle.app_id(app_id);
            handle.state(states);
            handle.done();
            state
                .foreign_toplevel_handles
                .entry(id)
                .or_default()
                .push(handle);
        }
    }

    fn can_view(_client: Client, _global_data: &()) -> bool {
        true
    }
}

impl Dispatch<ZwlrForeignToplevelManagerV1, (), FloworkState> for FloworkState {
    fn request(
        state: &mut FloworkState,
        client: &Client,
        manager: &ZwlrForeignToplevelManagerV1,
        request: zwlr_foreign_toplevel_manager_v1::Request,
        _data: &(),
        _dh: &DisplayHandle,
        _data_init: &mut DataInit<'_, FloworkState>,
    ) {
        match request {
            zwlr_foreign_toplevel_manager_v1::Request::Stop => {
                state
                    .foreign_toplevel_managers
                    .retain(|registered| registered.id() != manager.id());
                manager.finished();
            }
            _ => {}
        }
        let _ = client;
    }

    fn destroyed(
        state: &mut FloworkState,
        _client_id: ClientId,
        manager: &ZwlrForeignToplevelManagerV1,
        _data: &(),
    ) {
        state
            .foreign_toplevel_managers
            .retain(|registered| registered.id() != manager.id());
    }
}

impl Dispatch<ZwlrForeignToplevelHandleV1, u64, FloworkState> for FloworkState {
    fn request(
        state: &mut FloworkState,
        _client: &Client,
        handle: &ZwlrForeignToplevelHandleV1,
        request: zwlr_foreign_toplevel_handle_v1::Request,
        window_id: &u64,
        _dh: &DisplayHandle,
        _data_init: &mut DataInit<'_, FloworkState>,
    ) {
        if !state
            .foreign_toplevel_handles
            .get(window_id)
            .is_some_and(|handles| {
                handles
                    .iter()
                    .any(|registered| registered.id() == handle.id())
            })
        {
            return;
        }
        let result = match request {
            zwlr_foreign_toplevel_handle_v1::Request::SetMaximized => {
                state.handle_nested_window_action("maximize", &window_id.to_string())
            }
            zwlr_foreign_toplevel_handle_v1::Request::UnsetMaximized => {
                state.handle_nested_window_action("unmaximize", &window_id.to_string())
            }
            zwlr_foreign_toplevel_handle_v1::Request::SetMinimized => {
                state.handle_nested_window_action("minimize", &window_id.to_string())
            }
            zwlr_foreign_toplevel_handle_v1::Request::UnsetMinimized => {
                state.handle_nested_window_action("focus", &window_id.to_string())
            }
            zwlr_foreign_toplevel_handle_v1::Request::Activate { .. } => {
                state.handle_nested_window_action("focus", &window_id.to_string())
            }
            zwlr_foreign_toplevel_handle_v1::Request::Close => {
                state.handle_nested_window_action("close", &window_id.to_string())
            }
            zwlr_foreign_toplevel_handle_v1::Request::SetFullscreen { .. } => {
                state.handle_nested_window_action("fullscreen", &window_id.to_string())
            }
            zwlr_foreign_toplevel_handle_v1::Request::UnsetFullscreen => {
                state.handle_nested_window_action("unfullscreen", &window_id.to_string())
            }
            zwlr_foreign_toplevel_handle_v1::Request::SetRectangle { .. }
            | zwlr_foreign_toplevel_handle_v1::Request::Destroy => Ok(()),
            _ => Ok(()),
        };
        if let Err(error) = result {
            warn!("Could not handle foreign-toplevel request for window {window_id}: {error}");
        }
        state.publish_foreign_toplevel_state(*window_id);
        let _ = handle;
    }

    fn destroyed(
        state: &mut FloworkState,
        _client_id: ClientId,
        handle: &ZwlrForeignToplevelHandleV1,
        window_id: &u64,
    ) {
        if let Some(handles) = state.foreign_toplevel_handles.get_mut(window_id) {
            handles.retain(|registered| registered.id() != handle.id());
            if handles.is_empty() {
                state.foreign_toplevel_handles.remove(window_id);
            }
        }
    }
}

impl ClientDndGrabHandler for FloworkState {}

impl ServerDndGrabHandler for FloworkState {}

impl XdgDecorationHandler for FloworkState {
    fn new_decoration(&mut self, toplevel: ToplevelSurface) {
        toplevel.with_pending_state(|state| {
            state.decoration_mode = Some(DecorationMode::ServerSide);
        });
        toplevel.send_configure();
    }

    fn request_mode(&mut self, toplevel: ToplevelSurface, mode: DecorationMode) {
        toplevel.with_pending_state(|state| {
            state.decoration_mode = Some(mode);
        });
        toplevel.send_configure();
    }

    fn unset_mode(&mut self, toplevel: ToplevelSurface) {
        toplevel.with_pending_state(|state| {
            state.decoration_mode = Some(DecorationMode::ServerSide);
        });
        toplevel.send_configure();
    }
}

impl XdgShellHandler for FloworkState {
    fn xdg_shell_state(&mut self) -> &mut XdgShellState {
        &mut self.xdg_shell_state
    }

    fn new_toplevel(&mut self, surface: ToplevelSurface) {
        let window = Window::new_wayland_window(surface);
        let is_shell_window = self.is_shell_window(&window);
        if !is_shell_window {
            let id = self.next_window_id;
            self.next_window_id = self.next_window_id.saturating_add(1);
            self.window_ids.push((id, window.clone()));
            self.window_states.insert(id, ManagedWindowState::default());
            let managers = self.foreign_toplevel_managers.clone();
            for manager in managers {
                self.announce_foreign_toplevel(&manager, id);
            }
        }
        let initial_size = if is_shell_window {
            self.initial_shell_window_size()
        } else {
            self.initial_window_size()
        };
        if let (Some(toplevel), Some(size)) = (window.toplevel(), initial_size) {
            toplevel.with_pending_state(|state| {
                state.size = Some(size);
                if is_shell_window {
                    state.states.set(xdg_toplevel::State::Fullscreen);
                }
            });
            info!("Requesting initial xdg_toplevel size {}x{}", size.w, size.h);
        }
        let focus_surface = window.wl_surface().map(|surface| surface.into_owned());
        let location = if is_shell_window {
            self.space
                .output_geometry(&self.output)
                .map(|geometry| geometry.loc)
                .unwrap_or_default()
        } else {
            self.new_window_location()
        };
        if is_shell_window {
            info!(
                "Mapping shell xdg_toplevel at {},{}",
                location.x, location.y
            );
        } else {
            info!("Mapping xdg_toplevel at {},{}", location.x, location.y);
        }
        self.space.map_element(window, location, true);
        self.raise_header_shell_window();
        if let Some(surface) = focus_surface {
            let keyboard = self
                .seat
                .get_keyboard()
                .expect("nested seat keyboard was initialized");
            keyboard.set_focus(
                self,
                Some(surface),
                smithay::utils::SERIAL_COUNTER.next_serial(),
            );
        }
    }

    fn new_popup(&mut self, surface: PopupSurface, positioner: PositionerState) {
        if let Err(error) = self
            .popup_manager
            .track_popup(PopupKind::Xdg(surface.clone()))
        {
            warn!("Could not track xdg_popup: {error}");
            surface.send_popup_done();
            return;
        }

        let geometry = self
            .popup_geometry(&surface, positioner)
            .unwrap_or_else(|| {
                warn!("Could not constrain xdg_popup to its output; using the requested geometry.");
                positioner.get_geometry()
            });
        info!(
            "Configuring xdg_popup at ({}, {}) with size {}x{}; has_parent={}",
            geometry.loc.x,
            geometry.loc.y,
            geometry.size.w,
            geometry.size.h,
            surface.get_parent_surface().is_some()
        );
        surface.with_pending_state(|state| state.geometry = geometry);
        if let Err(error) = surface.send_configure() {
            warn!("Could not configure xdg_popup: {error}");
            surface.send_popup_done();
        }
    }

    fn reposition_request(
        &mut self,
        surface: PopupSurface,
        positioner: PositionerState,
        token: u32,
    ) {
        let geometry = self
            .popup_geometry(&surface, positioner)
            .unwrap_or_else(|| {
                warn!("Could not constrain repositioned xdg_popup; using the requested geometry.");
                positioner.get_geometry()
            });
        surface.with_pending_state(|state| state.geometry = geometry);
        surface.send_repositioned(token);
    }

    fn toplevel_destroyed(&mut self, surface: ToplevelSurface) {
        let wl_surface = surface.wl_surface().clone();
        let window = self
            .space
            .elements()
            .find(|window| window.wl_surface().as_deref() == Some(&wl_surface))
            .cloned();
        let destroyed_id = self.window_ids.iter().find_map(|(id, tracked_window)| {
            (tracked_window.wl_surface().as_deref() == Some(&wl_surface)).then_some(*id)
        });
        if let Some(id) = destroyed_id {
            self.close_foreign_toplevel(id);
        }
        self.window_ids.retain(|(_, tracked_window)| {
            tracked_window.wl_surface().as_deref() != Some(&wl_surface)
        });
        let live_ids = self
            .window_ids
            .iter()
            .map(|(id, _)| *id)
            .collect::<HashSet<_>>();
        self.window_states.retain(|id, _| live_ids.contains(id));
        if let Some(window) = window {
            self.space.unmap_elem(&window);
            info!("Unmapped destroyed xdg_toplevel");
        }

        let keyboard = self
            .seat
            .get_keyboard()
            .expect("nested seat keyboard was initialized");
        if keyboard
            .current_focus()
            .is_some_and(|focus| focus.same_client_as(&wl_surface.id()))
        {
            let focus = self
                .space
                .elements()
                .rev()
                .find_map(|window| window.wl_surface().map(|surface| surface.into_owned()));
            keyboard.set_focus(self, focus, smithay::utils::SERIAL_COUNTER.next_serial());
        }
    }

    fn maximize_request(&mut self, surface: ToplevelSurface) {
        self.handle_xdg_toplevel_action(&surface, "maximize");
    }

    fn unmaximize_request(&mut self, surface: ToplevelSurface) {
        self.handle_xdg_toplevel_action(&surface, "unmaximize");
    }

    fn fullscreen_request(
        &mut self,
        surface: ToplevelSurface,
        _output: Option<smithay::reexports::wayland_server::protocol::wl_output::WlOutput>,
    ) {
        self.handle_xdg_toplevel_action(&surface, "fullscreen");
    }

    fn unfullscreen_request(&mut self, surface: ToplevelSurface) {
        self.handle_xdg_toplevel_action(&surface, "unfullscreen");
    }

    fn minimize_request(&mut self, surface: ToplevelSurface) {
        self.handle_xdg_toplevel_action(&surface, "minimize");
    }

    fn resize_request(
        &mut self,
        surface: ToplevelSurface,
        _seat: smithay::reexports::wayland_server::protocol::wl_seat::WlSeat,
        serial: Serial,
        edges: xdg_toplevel::ResizeEdge,
    ) {
        if self.is_shell_surface(surface.wl_surface()) {
            info!("Ignoring resize request for the Flowork shell surface.");
            return;
        }
        if matches!(edges, xdg_toplevel::ResizeEdge::None) {
            warn!("Ignoring toplevel resize request without a resize edge.");
            return;
        }
        if !self.pointer.has_grab(serial) {
            warn!("Ignoring toplevel resize request with an invalid pointer serial.");
            return;
        }

        let Some(start_data) = self.pointer.grab_start_data() else {
            warn!("Ignoring toplevel resize request without pointer grab start data.");
            return;
        };
        let Some((focus, _)) = start_data.focus.as_ref() else {
            warn!("Ignoring toplevel resize request without pointer focus.");
            return;
        };
        if !focus.same_client_as(&surface.wl_surface().id()) {
            warn!("Ignoring toplevel resize request from a client without pointer focus.");
            return;
        }

        let Some(window) = self
            .space
            .elements()
            .find(|window| window.wl_surface().as_deref() == Some(surface.wl_surface()))
            .cloned()
        else {
            warn!("Ignoring toplevel resize request for an unmapped window.");
            return;
        };
        let Some(initial_location) = self.space.element_location(&window) else {
            warn!("Ignoring toplevel resize request for a window outside the desktop space.");
            return;
        };
        let initial_size = window.geometry().size;
        if initial_size.w <= 0 || initial_size.h <= 0 {
            warn!("Ignoring toplevel resize request for a window without a committed size.");
            return;
        }
        let (min_size, max_size) = toplevel_size_hints(surface.wl_surface());

        info!(
            "Starting xdg_toplevel resize from {}x{} at {edges:?}",
            initial_size.w, initial_size.h
        );
        let pointer = self.pointer.clone();
        pointer.set_grab(
            self,
            WindowInteractiveGrab {
                start_data,
                window,
                initial_location,
                resize: Some(WindowResize {
                    toplevel: surface,
                    edges,
                    initial_size,
                    min_size,
                    max_size,
                }),
            },
            serial,
            Focus::Keep,
        );
    }

    fn move_request(
        &mut self,
        surface: ToplevelSurface,
        _seat: smithay::reexports::wayland_server::protocol::wl_seat::WlSeat,
        serial: smithay::utils::Serial,
    ) {
        if self.is_shell_surface(surface.wl_surface()) {
            info!("Ignoring move request for the Flowork shell surface.");
            return;
        }
        if !self.pointer.has_grab(serial) {
            warn!("Ignoring toplevel move request with an invalid pointer serial.");
            return;
        }

        let Some(start_data) = self.pointer.grab_start_data() else {
            warn!("Ignoring toplevel move request without pointer grab start data.");
            return;
        };
        let Some((focus, _)) = start_data.focus.as_ref() else {
            warn!("Ignoring toplevel move request without pointer focus.");
            return;
        };
        if !focus.same_client_as(&surface.wl_surface().id()) {
            warn!("Ignoring toplevel move request from a client without pointer focus.");
            return;
        }

        let Some(window) = self
            .space
            .elements()
            .find(|window| window.wl_surface().as_deref() == Some(surface.wl_surface()))
            .cloned()
        else {
            warn!("Ignoring toplevel move request for an unmapped window.");
            return;
        };
        let Some(initial_location) = self.space.element_location(&window) else {
            warn!("Ignoring toplevel move request for a window outside the desktop space.");
            return;
        };

        info!(
            "Starting xdg_toplevel move from {},{}",
            initial_location.x, initial_location.y
        );
        let pointer = self.pointer.clone();
        pointer.set_grab(
            self,
            WindowInteractiveGrab {
                start_data,
                window,
                initial_location,
                resize: None,
            },
            serial,
            Focus::Keep,
        );
    }

    fn grab(
        &mut self,
        surface: PopupSurface,
        _seat: smithay::reexports::wayland_server::protocol::wl_seat::WlSeat,
        serial: Serial,
    ) {
        let popup = PopupKind::Xdg(surface);
        let root_surface = match find_popup_root_surface(&popup) {
            Ok(surface) => surface,
            Err(error) => {
                warn!("Ignoring xdg_popup grab with no live root surface: {error}");
                return;
            }
        };
        if !self.has_input_serial_from_client(serial, &root_surface) {
            warn!("Ignoring xdg_popup grab with an invalid or unrelated input serial.");
            return;
        }

        let popup_grab =
            match self
                .popup_manager
                .grab_popup(root_surface, popup, &self.seat, serial)
            {
                Ok(grab) => grab,
                Err(error) => {
                    warn!("Could not grab xdg_popup: {error}");
                    return;
                }
            };

        info!("Accepted xdg_popup grab from a validated input serial.");
        let keyboard = self
            .seat
            .get_keyboard()
            .expect("nested seat keyboard was initialized");
        keyboard.set_grab(self, PopupKeyboardGrab::new(&popup_grab), serial);
        if let Some(focus) = popup_grab.current_grab() {
            keyboard.set_focus(self, Some(focus), serial);
        }

        let pointer = self.pointer.clone();
        pointer.set_grab(
            self,
            PopupPointerGrab::new(&popup_grab),
            serial,
            Focus::Keep,
        );
    }
}

#[cfg(feature = "xwayland-compat")]
impl XWaylandShellHandler for FloworkState {
    fn xwayland_shell_state(&mut self) -> &mut XWaylandShellState {
        &mut self.xwayland_shell_state
    }

    fn surface_associated(&mut self, _xwm: XwmId, _surface: WlSurface, window: X11Surface) {
        if window.is_mapped() {
            self.map_x11_window(window, None);
        }
    }
}

#[cfg(feature = "xwayland-compat")]
impl XwmHandler for FloworkState {
    fn xwm_state(&mut self, _xwm: XwmId) -> &mut X11Wm {
        self.xwm
            .as_mut()
            .expect("X11 window-manager events require an active XWayland server")
    }

    fn new_window(&mut self, _xwm: XwmId, window: X11Surface) {
        info!("XWayland created X11 window {}.", window.window_id());
    }

    fn new_override_redirect_window(&mut self, _xwm: XwmId, window: X11Surface) {
        info!(
            "XWayland created override-redirect window {}.",
            window.window_id()
        );
    }

    fn map_window_request(&mut self, _xwm: XwmId, window: X11Surface) {
        if let Err(error) = window.set_mapped(true) {
            warn!("Could not map X11 window {}: {error}", window.window_id());
            return;
        }
        self.map_x11_window(window, None);
    }

    fn mapped_override_redirect_window(&mut self, _xwm: XwmId, window: X11Surface) {
        let location = window.geometry().loc;
        self.map_x11_window(window, Some(location));
    }

    fn unmapped_window(&mut self, _xwm: XwmId, window: X11Surface) {
        self.unmap_x11_window(&window);
    }

    fn destroyed_window(&mut self, _xwm: XwmId, window: X11Surface) {
        self.unmap_x11_window(&window);
    }

    fn configure_request(
        &mut self,
        _xwm: XwmId,
        window: X11Surface,
        _x: Option<i32>,
        _y: Option<i32>,
        _width: Option<u32>,
        _height: Option<u32>,
        _reorder: Option<Reorder>,
    ) {
        if window.is_override_redirect() {
            return;
        }

        let Some(work_area) = self
            .space
            .output_geometry(&self.output)
            .map(application_work_area)
        else {
            warn!(
                "Could not maximize X11 window {} because the output has no work area.",
                window.window_id()
            );
            return;
        };
        let geometry = Rectangle::new((0, 0).into(), work_area.size);
        if let Err(error) = window.configure(geometry) {
            warn!(
                "Could not keep X11 window {} maximized to the work area: {error}",
                window.window_id()
            );
        }
    }

    fn configure_notify(
        &mut self,
        _xwm: XwmId,
        window: X11Surface,
        geometry: Rectangle<i32, Logical>,
        _above: Option<smithay::xwayland::xwm::X11Window>,
    ) {
        if window.is_override_redirect() {
            self.map_x11_window(window, Some(geometry.loc));
        }
    }

    fn resize_request(
        &mut self,
        _xwm: XwmId,
        _window: X11Surface,
        _button: u32,
        _resize_edge: ResizeEdge,
    ) {
    }

    fn move_request(&mut self, _xwm: XwmId, _window: X11Surface, _button: u32) {}

    fn send_selection(
        &mut self,
        _xwm: XwmId,
        _selection: SelectionTarget,
        _mime_type: String,
        _fd: OwnedFd,
    ) {
        warn!("XWayland clipboard transfers are not supported yet.");
    }
}

delegate_compositor!(FloworkState);
delegate_data_device!(FloworkState);
smithay::delegate_layer_shell!(FloworkState);
delegate_primary_selection!(FloworkState);
smithay::delegate_dmabuf!(FloworkState);
delegate_output!(FloworkState);
delegate_seat!(FloworkState);
delegate_shm!(FloworkState);
delegate_xdg_shell!(FloworkState);
delegate_xdg_decoration!(FloworkState);
#[cfg(feature = "xwayland-compat")]
smithay::delegate_xwayland_shell!(FloworkState);

fn create_wayland_loop(
) -> Result<(EventLoop<'static, FloworkState>, DisplayHandle, String), Box<dyn Error>> {
    let event_loop = EventLoop::<FloworkState>::try_new()?;
    let display = Display::<FloworkState>::new()?;
    let display_handle = display.handle();
    let loop_handle = event_loop.handle();

    let socket = smithay::wayland::socket::ListeningSocketSource::new_auto()?;
    let socket_name = socket.socket_name().to_string_lossy().into_owned();
    loop_handle.insert_source(socket, |stream, _, state| {
        if let Err(error) = state
            .display_handle
            .insert_client(stream, Arc::new(WaylandClientState::default()))
        {
            warn!("Could not accept Wayland client: {error}");
        }
    })?;
    loop_handle.insert_source(
        Generic::new(display, Interest::READ, CalloopMode::Level),
        |_, display, state| {
            let dispatch_result = unsafe { display.get_mut().dispatch_clients(state) };
            dispatch_result.map_err(io::Error::other)?;
            Ok(PostAction::Continue)
        },
    )?;

    Ok((event_loop, display_handle, socket_name))
}

#[allow(clippy::type_complexity)]
fn create_state(
    mut backend: GraphicsBackend,
    output: Output,
    display_handle: &DisplayHandle,
    loop_handle: &LoopHandle<'_, FloworkState>,
    socket_name: &str,
    seat_name: &str,
) -> Result<(FloworkState, Option<SocketPathCleanup>), Box<dyn Error>> {
    output.create_global::<FloworkState>(display_handle);

    let compositor_state = CompositorState::new::<FloworkState>(display_handle);
    let mut shm_state = ShmState::new::<FloworkState>(display_handle, vec![]);
    shm_state.update_formats(backend.renderer().shm_formats());
    let screencopy_global =
        display_handle.create_global::<FloworkState, ZwlrScreencopyManagerV1, _>(3, ());
    let foreign_toplevel_global =
        display_handle.create_global::<FloworkState, ZwlrForeignToplevelManagerV1, _>(3, ());
    let mut dmabuf_state = DmabufState::new();
    let dmabuf_global = dmabuf_state
        .create_global::<FloworkState>(display_handle, backend.renderer().dmabuf_formats());
    let xdg_shell_state = XdgShellState::new::<FloworkState>(display_handle);
    let xdg_decoration_state = XdgDecorationState::new::<FloworkState>(display_handle);
    let layer_shell_state = WlrLayerShellState::new::<FloworkState>(display_handle);
    #[cfg(feature = "xwayland-compat")]
    let xwayland_shell_state = XWaylandShellState::new::<FloworkState>(display_handle);
    let output_manager_state =
        OutputManagerState::new_with_xdg_output::<FloworkState>(display_handle);
    let data_device_state = DataDeviceState::new::<FloworkState>(display_handle);
    let primary_selection_state = PrimarySelectionState::new::<FloworkState>(display_handle);
    let mut seat_state = SeatState::new();
    let mut seat = seat_state.new_wl_seat(display_handle, seat_name);
    let pointer = seat.add_pointer();
    let keyboard_layout = std::env::var("FLOWORK_XKB_LAYOUT").unwrap_or_else(|_| "us".to_string());
    let mut xkb_config = XkbConfig::default();
    xkb_config.layout = &keyboard_layout;
    let repeat_rate = input_i32_setting("FLOWORK_KEY_REPEAT_RATE", 25, 0, 1000);
    let repeat_delay = input_i32_setting("FLOWORK_KEY_REPEAT_DELAY", 200, 0, 5000);
    let keyboard = seat.add_keyboard(xkb_config, repeat_rate, repeat_delay)?;
    keyboard.change_repeat_info(repeat_rate, repeat_delay);
    let mut space = Space::default();
    space.map_output(&output, (0, 0));
    #[cfg(feature = "nested-winit")]
    let damage_tracker = OutputDamageTracker::from_output(&output);
    let shell_executable = std::env::var_os("FLOWORK_SHELL_EXECUTABLE");
    let mut ipc_socket_cleanup = None;
    let ipc_socket_path = if shell_executable.is_some() {
        let runtime_dir = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .ok_or("XDG_RUNTIME_DIR is required for nested shell IPC")?;
        let path = runtime_dir.join(format!("flowork-nested-{}.sock", std::process::id()));
        let listener = UnixListener::bind(&path)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        listener.set_nonblocking(true)?;
        ipc_socket_cleanup = Some(SocketPathCleanup(path.clone()));
        loop_handle.insert_source(
            Generic::new(listener, Interest::READ, CalloopMode::Level),
            |_, listener, state| loop {
                let (mut stream, _) = match listener.accept() {
                    Ok(connection) => connection,
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                        break Ok(PostAction::Continue)
                    }
                    Err(error) => {
                        warn!("Could not accept nested shell IPC client: {error}");
                        break Ok(PostAction::Continue);
                    }
                };
                let _ = stream.set_read_timeout(Some(Duration::from_millis(100)));
                let _ = stream.set_write_timeout(Some(Duration::from_millis(100)));
                let response = match stream.try_clone() {
                    Ok(reader_stream) => {
                        let mut request = String::new();
                        match BufReader::new(reader_stream)
                            .take(4096)
                            .read_line(&mut request)
                        {
                            Ok(0) => json!({
                                "ok": false,
                                "error": "Empty nested IPC request.",
                            }),
                            Ok(_) => state
                                .handle_nested_ipc_request(request.trim_end_matches(['\r', '\n'])),
                            Err(error) => {
                                warn!("Could not read nested shell IPC request: {error}");
                                json!({
                                    "ok": false,
                                    "error": "Could not read nested IPC request.",
                                })
                            }
                        }
                    }
                    Err(error) => {
                        warn!("Could not prepare nested shell IPC response: {error}");
                        continue;
                    }
                };
                match serde_json::to_vec(&response) {
                    Ok(mut bytes) => {
                        bytes.push(b'\n');
                        if let Err(error) = stream.write_all(&bytes) {
                            warn!("Could not write nested shell IPC response: {error}");
                        }
                    }
                    Err(error) => warn!("Could not encode nested IPC response: {error}"),
                }
            },
        )?;
        Some(path)
    } else {
        None
    };
    let state = FloworkState {
        display_handle: display_handle.clone(),
        backend,
        compositor_state,
        shm_state,
        _screencopy_global: screencopy_global,
        _foreign_toplevel_global: foreign_toplevel_global,
        xdg_shell_state,
        _xdg_decoration_state: xdg_decoration_state,
        layer_shell_state,
        #[cfg(feature = "xwayland-compat")]
        xwayland_shell_state,
        #[cfg(feature = "xwayland-compat")]
        xwm: None,
        dmabuf_state,
        _dmabuf_global: dmabuf_global,
        _output_manager_state: output_manager_state,
        data_device_state,
        primary_selection_state,
        seat_state,
        seat,
        pointer,
        cursor_image: CursorImageStatus::default_named(),
        last_pointer_motion_time: 0,
        pointer_motion_logged: false,
        pointer_hit_test_logged: false,
        keyboard_input_logged: false,
        mrflow_shortcut_key_held: false,
        wayland_display: socket_name.to_owned(),
        #[cfg(feature = "drm")]
        named_cursor_parts: default_named_cursor_parts(),
        popup_manager: PopupManager::default(),
        input_serials: VecDeque::new(),
        output,
        space,
        #[cfg(feature = "nested-winit")]
        damage_tracker,
        shell_pid: None,
        shell_executable,
        ipc_socket_path,
        shell_child: None,
        exit_requested: false,
        window_ids: Vec::new(),
        window_states: HashMap::new(),
        next_window_id: 1,
        focus_history: VecDeque::new(),
        alt_tab_candidates: VecDeque::new(),
        alt_tab_index: 0,
        alt_tab_active: false,
        pending_screenshot: None,
        pending_screencopies: VecDeque::new(),
        header_menu_open: false,
        foreign_toplevel_managers: Vec::new(),
        foreign_toplevel_handles: HashMap::new(),
    };

    Ok((state, ipc_socket_cleanup))
}

#[cfg(feature = "xwayland-compat")]
fn start_xwayland(
    display_handle: &DisplayHandle,
    loop_handle: &LoopHandle<'static, FloworkState>,
) -> Result<(), Box<dyn Error>> {
    let (xwayland, client) = XWayland::spawn(
        display_handle,
        None,
        std::iter::empty::<(String, String)>(),
        true,
        Stdio::null(),
        Stdio::inherit(),
        |_| {},
    )?;
    let wm_loop_handle = loop_handle.clone();
    loop_handle.insert_source(xwayland, move |event, _, state| match event {
        XWaylandEvent::Ready {
            x11_socket,
            display_number,
        } => match X11Wm::start_wm(wm_loop_handle.clone(), x11_socket, client.clone()) {
            Ok(xwm) => {
                state.xwm = Some(xwm);
                let x11_display = format!(":{display_number}");
                info!("Nested XWayland server ready on DISPLAY={x11_display}");
                if let Err(error) = state.spawn_nested_shell(Some(&x11_display)) {
                    warn!("Could not start the nested shell client: {error}");
                }
            }
            Err(error) => {
                warn!("Could not start the nested X11 window manager: {error}");
                if let Err(error) = state.spawn_nested_shell(None) {
                    warn!("Could not start the nested shell client: {error}");
                }
            }
        },
        XWaylandEvent::Error => {
            warn!("XWayland failed to start; X11 applications will be unavailable.");
            if let Err(error) = state.spawn_nested_shell(None) {
                warn!("Could not start the nested shell client: {error}");
            }
        }
    })?;
    Ok(())
}

#[cfg(feature = "xwayland-compat")]
fn start_xwayland_if_available(
    display_handle: &DisplayHandle,
    loop_handle: &LoopHandle<'static, FloworkState>,
) -> bool {
    if !xwayland_compatibility_enabled() {
        info!("XWayland compatibility is disabled; set FLOWORK_ENABLE_XWAYLAND=1 to enable it.");
        return false;
    }

    if !xwayland_executable_available() {
        info!("XWayland executable not installed; starting native Wayland clients only.");
        return false;
    }

    match start_xwayland(display_handle, loop_handle) {
        Ok(()) => true,
        Err(error) => {
            warn!("XWayland unavailable; continuing with native Wayland clients only: {error}");
            false
        }
    }
}

#[cfg(feature = "xwayland-compat")]
fn xwayland_compatibility_enabled() -> bool {
    xwayland_compatibility_enabled_in(std::env::var_os("FLOWORK_ENABLE_XWAYLAND").as_deref())
}

#[cfg(feature = "xwayland-compat")]
fn xwayland_compatibility_enabled_in(value: Option<&std::ffi::OsStr>) -> bool {
    value == Some(std::ffi::OsStr::new("1"))
}

#[cfg(feature = "xwayland-compat")]
fn xwayland_executable_available() -> bool {
    xwayland_executable_available_in(std::env::var_os("PATH").as_deref())
}

#[cfg(feature = "xwayland-compat")]
fn xwayland_executable_available_in(path: Option<&std::ffi::OsStr>) -> bool {
    path.is_some_and(|path| {
        std::env::split_paths(path)
            .map(|directory| directory.join("Xwayland"))
            .any(|candidate| {
                fs::metadata(candidate).is_ok_and(|metadata| {
                    metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
                })
            })
    })
}

#[cfg(not(feature = "xwayland-compat"))]
fn start_xwayland_if_available(
    _display_handle: &DisplayHandle,
    _loop_handle: &LoopHandle<'static, FloworkState>,
) -> bool {
    info!("XWayland support is not compiled; build with --features xwayland-compat to enable it.");
    false
}

#[cfg(feature = "nested-winit")]
fn copy_winit_frame(
    renderer: &mut GlesRenderer,
    framebuffer: &GlesTarget<'_>,
    output_size: Size<i32, Buffer>,
) -> Result<GlesMapping, Box<dyn Error>> {
    Ok(renderer.copy_framebuffer(
        framebuffer,
        Rectangle::from_size(output_size),
        Fourcc::Abgr8888,
    )?)
}

fn write_renderer_frame(
    renderer: &mut GlesRenderer,
    mapping: &GlesMapping,
    output_size: Size<i32, Buffer>,
    path: &std::path::Path,
) -> Result<(), Box<dyn Error>> {
    let pixels = map_renderer_frame_pixels(renderer, mapping, output_size)?;
    write_png_atomically(output_size.w as u32, output_size.h as u32, &pixels, path)
}

fn map_renderer_frame_pixels(
    renderer: &mut GlesRenderer,
    mapping: &GlesMapping,
    output_size: Size<i32, Buffer>,
) -> Result<Vec<u8>, Box<dyn Error>> {
    let pixels = renderer.map_texture(mapping)?;
    let row_bytes = usize::try_from(output_size.w)?
        .checked_mul(4)
        .ok_or("Screenshot row size overflow.")?;
    let expected_len = row_bytes
        .checked_mul(usize::try_from(output_size.h)?)
        .ok_or("Screenshot size overflow.")?;
    if pixels.len() != expected_len {
        return Err(format!(
            "Smithay returned {} screenshot bytes; expected {expected_len}.",
            pixels.len()
        )
        .into());
    }

    let mut rgba = pixels.to_vec();
    if mapping.flipped() {
        for row in 0..(output_size.h as usize / 2) {
            let opposite = output_size.h as usize - row - 1;
            let (top, remainder) = rgba.split_at_mut(opposite * row_bytes);
            let first = &mut top[row * row_bytes..(row + 1) * row_bytes];
            let second = &mut remainder[..row_bytes];
            first.swap_with_slice(second);
        }
    }

    Ok(rgba)
}

fn complete_screencopy_requests(
    renderer: &mut GlesRenderer,
    mapping: &GlesMapping,
    output_size: Size<i32, Buffer>,
    pending_screencopies: &mut VecDeque<PendingScreencopy>,
) {
    if pending_screencopies.is_empty() {
        return;
    }

    let pixels = match map_renderer_frame_pixels(renderer, mapping, output_size) {
        Ok(pixels) => pixels,
        Err(error) => {
            warn!("Could not map a Wayland screencopy frame: {error}");
            for pending in pending_screencopies.drain(..) {
                let _ = pending.buffer.release();
                let _ = pending
                    .frame
                    .send_event(zwlr_screencopy_frame_v1::Event::Failed);
            }
            return;
        }
    };

    for pending in pending_screencopies.drain(..) {
        let write_result =
            write_screencopy_buffer(&pixels, output_size, &pending.buffer, pending.region);
        let _ = pending.buffer.release();
        match write_result {
            Ok(()) => {
                if pending.with_damage {
                    let _ = pending
                        .frame
                        .send_event(zwlr_screencopy_frame_v1::Event::Damage {
                            x: 0,
                            y: 0,
                            width: pending.region.size.w as u32,
                            height: pending.region.size.h as u32,
                        });
                }
                let _ = pending
                    .frame
                    .send_event(zwlr_screencopy_frame_v1::Event::Flags {
                        flags: WEnum::Value(zwlr_screencopy_frame_v1::Flags::empty()),
                    });
                let timestamp = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default();
                let seconds = timestamp.as_secs();
                let _ = pending
                    .frame
                    .send_event(zwlr_screencopy_frame_v1::Event::Ready {
                        tv_sec_hi: (seconds >> 32) as u32,
                        tv_sec_lo: seconds as u32,
                        tv_nsec: timestamp.subsec_nanos(),
                    });
            }
            Err(error) => {
                warn!("Could not write a Wayland screencopy buffer: {error}");
                let _ = pending
                    .frame
                    .send_event(zwlr_screencopy_frame_v1::Event::Failed);
            }
        }
    }
}

fn fail_pending_screencopies(pending_screencopies: &mut VecDeque<PendingScreencopy>) {
    for pending in pending_screencopies.drain(..) {
        let _ = pending.buffer.release();
        let _ = pending
            .frame
            .send_event(zwlr_screencopy_frame_v1::Event::Failed);
    }
}

fn write_screencopy_buffer(
    pixels: &[u8],
    output_size: Size<i32, Buffer>,
    buffer: &WlBuffer,
    region: Rectangle<i32, Buffer>,
) -> Result<(), Box<dyn Error>> {
    with_buffer_contents_mut(buffer, |destination, len, data| {
        copy_rgba_region_to_shm(pixels, output_size, region, destination, len, data)
    })?
    .map_err(io::Error::other)?;
    Ok(())
}

fn copy_rgba_region_to_shm(
    pixels: &[u8],
    output_size: Size<i32, Buffer>,
    region: Rectangle<i32, Buffer>,
    destination: *mut u8,
    destination_len: usize,
    data: BufferData,
) -> Result<(), &'static str> {
    if output_size.w <= 0
        || output_size.h <= 0
        || region.loc.x < 0
        || region.loc.y < 0
        || region.loc.x.saturating_add(region.size.w) > output_size.w
        || region.loc.y.saturating_add(region.size.h) > output_size.h
        || !valid_screencopy_buffer_data(data, destination_len, region)
        || destination.is_null()
    {
        return Err("buffer dimensions, format, or region do not match the capture");
    }
    let expected_len = usize::try_from(output_size.w)
        .ok()
        .and_then(|width| width.checked_mul(4))
        .and_then(|row| {
            usize::try_from(output_size.h)
                .ok()
                .and_then(|height| row.checked_mul(height))
        })
        .ok_or("source frame size overflow")?;
    if pixels.len() != expected_len {
        return Err("source frame has an invalid byte length");
    }

    let stride = data.stride as usize;
    let base_offset = data.offset as usize;
    let width = region.size.w as usize;
    for row in 0..region.size.h as usize {
        let source_y = region.loc.y as usize + row;
        let destination_row = base_offset + row * stride;
        for column in 0..width {
            let source_x = region.loc.x as usize + column;
            let source_offset = (source_y * output_size.w as usize + source_x) * 4;
            let destination_offset = destination_row + column * 4;
            unsafe {
                let target = destination.add(destination_offset);
                std::ptr::copy_nonoverlapping(pixels.as_ptr().add(source_offset), target, 4);
                let red = *target;
                *target = *target.add(2);
                *target.add(2) = red;
                if data.format == wl_shm::Format::Xrgb8888 {
                    *target.add(3) = 0xff;
                }
            }
        }
    }
    Ok(())
}

fn write_png_atomically(
    width: u32,
    height: u32,
    pixels: &[u8],
    path: &std::path::Path,
) -> Result<(), Box<dyn Error>> {
    let temporary_path = path.with_extension("png.partial");
    let write_result = (|| {
        let file = fs::File::create(&temporary_path)?;
        let mut encoder = png::Encoder::new(file, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.write_header()?.write_image_data(pixels)?;
        Ok::<(), Box<dyn Error>>(())
    })();

    if let Err(error) = write_result {
        if let Err(cleanup_error) = fs::remove_file(&temporary_path) {
            if cleanup_error.kind() != io::ErrorKind::NotFound {
                warn!("Could not clean up incomplete screenshot: {cleanup_error}");
            }
        }
        return Err(error);
    }

    if let Err(error) = fs::rename(&temporary_path, path) {
        if let Err(cleanup_error) = fs::remove_file(&temporary_path) {
            if cleanup_error.kind() != io::ErrorKind::NotFound {
                warn!("Could not clean up incomplete screenshot: {cleanup_error}");
            }
        }
        return Err(error.into());
    }

    Ok(())
}

#[cfg(feature = "nested-winit")]
fn run_winit() -> Result<(), Box<dyn Error>> {
    let (mut event_loop, display_handle, socket_name) = create_wayland_loop()?;
    let loop_handle = event_loop.handle();

    let attributes = WindowAttributes::default()
        .with_title("Flowork Smithay - Nested Compositor")
        .with_inner_size(LogicalSize::new(1280.0, 720.0))
        .with_resizable(true);
    let (mut winit_backend, mut window_events) =
        winit::init_from_attributes::<GlesRenderer>(attributes)?;
    winit_backend.renderer().bind_wl_display(&display_handle)?;
    let mode = Mode {
        size: winit_backend.window_size(),
        refresh: 60_000,
    };
    let output = Output::new(
        "flowork-nested".into(),
        PhysicalProperties {
            size: (0, 0).into(),
            subpixel: Subpixel::Unknown,
            make: "Flowork".into(),
            model: "Nested".into(),
        },
    );
    output.change_current_state(
        Some(mode),
        Some(Transform::Flipped180),
        None,
        Some((0, 0).into()),
    );
    output.set_preferred(mode);

    let (mut state, _ipc_socket_cleanup) = create_state(
        GraphicsBackend::Winit(winit_backend),
        output,
        &display_handle,
        &loop_handle,
        &socket_name,
        "flowork-nested",
    )?;
    if !start_xwayland_if_available(&display_handle, &loop_handle) {
        state.spawn_nested_shell(None)?;
    }

    info!("Nested Wayland socket ready: {socket_name}");
    info!("Connect a client with WAYLAND_DISPLAY={socket_name}; close the window to exit.");

    let mut running = true;
    let start_time = Instant::now();
    while running && !state.exit_requested {
        let status = window_events.dispatch_new_events(|event| match event {
            WinitEvent::CloseRequested => running = false,
            WinitEvent::Input(event) => state.handle_input(event),
            WinitEvent::Resized { size, .. } => {
                let mode = Mode {
                    size,
                    refresh: 60_000,
                };
                state
                    .output
                    .change_current_state(Some(mode), None, None, None);
                state.output.set_preferred(mode);
                state.space.map_output(&state.output, (0, 0));
            }
            _ => {}
        });

        if !running || matches!(status, PumpStatus::Exit(_)) {
            break;
        }

        state.space.refresh();
        state.popup_manager.cleanup();
        // Avoid NVIDIA's failing buffer-age query; age zero forces a full repaint.
        let age = 0;
        let output_size = state
            .output
            .current_mode()
            .map(|mode| Size::<i32, Buffer>::from((mode.size.w, mode.size.h)));
        let backend = match &mut state.backend {
            GraphicsBackend::Winit(backend) => backend,
            #[cfg(feature = "drm")]
            GraphicsBackend::Drm(_) => {
                return Err("The DRM backend cannot be run through the Winit event loop.".into());
            }
        };
        let (renderer, mut framebuffer) = backend.bind()?;
        let elements =
            space_render_elements::<_, Window, _>(renderer, [&state.space], &state.output, 1.0)?;
        let result = state.damage_tracker.render_output(
            renderer,
            &mut framebuffer,
            age,
            &elements,
            [0.055, 0.075, 0.105, 1.0],
        )?;
        let screenshot_path = state.pending_screenshot.take();
        let capture_requested = screenshot_path.is_some() || !state.pending_screencopies.is_empty();
        let capture = if capture_requested {
            match output_size {
                Some(size) => match copy_winit_frame(renderer, &framebuffer, size) {
                    Ok(mapping) => Some((screenshot_path, size, mapping)),
                    Err(error) => {
                        if let Some(path) = screenshot_path {
                            let _ = fs::remove_file(path);
                        }
                        warn!("Could not capture Smithay output: {error}");
                        fail_pending_screencopies(&mut state.pending_screencopies);
                        None
                    }
                },
                None => {
                    if let Some(path) = screenshot_path {
                        let _ = fs::remove_file(path);
                    }
                    warn!("Could not capture Smithay output: output mode is unavailable.");
                    fail_pending_screencopies(&mut state.pending_screencopies);
                    None
                }
            }
        } else {
            None
        };
        drop(framebuffer);
        if let Some(damage) = result.damage {
            backend.submit(Some(damage))?;
        }
        if let Some((path, size, mapping)) = capture {
            complete_screencopy_requests(
                backend.renderer(),
                &mapping,
                size,
                &mut state.pending_screencopies,
            );
            if let Some(path) = path {
                if let Err(error) = write_renderer_frame(backend.renderer(), &mapping, size, &path)
                {
                    let _ = fs::remove_file(&path);
                    warn!("Could not capture Smithay output: {error}");
                }
            }
        }

        let output = state.output.clone();
        let frame_time = start_time.elapsed();
        for window in state.space.elements() {
            window.send_frame(
                &output,
                frame_time,
                Some(Duration::from_millis(16)),
                |_, _| Some(output.clone()),
            );
        }

        event_loop.dispatch(Some(Duration::from_millis(4)), &mut state)?;
        state.display_handle.flush_clients()?;
        thread::sleep(Duration::from_millis(12));
    }

    if let Some(child) = state.shell_child.as_mut() {
        if child.try_wait()?.is_none() {
            child.kill()?;
        }
        let _ = child.wait()?;
    }

    Ok(())
}

#[cfg(feature = "drm")]
fn default_named_cursor_parts() -> Vec<(Point<i32, Logical>, SolidColorBuffer)> {
    const ARROW_ROWS: &[(i32, i32)] = &[
        (0, 2),
        (0, 4),
        (0, 6),
        (0, 8),
        (0, 10),
        (0, 12),
        (0, 14),
        (0, 16),
        (0, 18),
        (0, 18),
        (0, 16),
        (0, 14),
        (0, 12),
        (0, 10),
        (0, 8),
        (0, 7),
        (1, 7),
        (2, 8),
        (3, 9),
        (4, 10),
        (5, 11),
        (6, 12),
        (7, 13),
        (8, 14),
    ];

    let mut parts = Vec::with_capacity(ARROW_ROWS.len() * 2);
    for (y, (x, width)) in ARROW_ROWS.iter().copied().enumerate() {
        parts.push((
            Point::from((x, y as i32)),
            SolidColorBuffer::new((width, 1), [0.0, 0.0, 0.0, 1.0]),
        ));
    }
    for (y, (x, width)) in ARROW_ROWS.iter().copied().enumerate().skip(1) {
        if width > 2 {
            parts.push((
                Point::from((x + 1, y as i32)),
                SolidColorBuffer::new((width - 2, 1), [1.0, 1.0, 1.0, 1.0]),
            ));
        }
    }
    parts
}

#[cfg(feature = "drm")]
fn render_drm_frame(state: &mut FloworkState, frame_time: Duration) -> Result<(), Box<dyn Error>> {
    let cursor_visible = !matches!(&state.cursor_image, CursorImageStatus::Hidden);
    let cursor = match &state.cursor_image {
        CursorImageStatus::Surface(surface) => {
            let hotspot = compositor::with_states(surface, |states| {
                states
                    .data_map
                    .get::<CursorImageSurfaceData>()
                    .map(|data| data.lock().unwrap().hotspot)
            })
            .unwrap_or_default();
            Some((
                surface.clone(),
                state.pointer.current_location() - hotspot.to_f64(),
            ))
        }
        CursorImageStatus::Hidden | CursorImageStatus::Named(_) => None,
    };
    #[cfg(feature = "nested-winit")]
    let GraphicsBackend::Drm(backend) = &mut state.backend
    else {
        return Err("The DRM frame loop received a non-DRM backend.".into());
    };
    #[cfg(not(feature = "nested-winit"))]
    let GraphicsBackend::Drm(backend) = &mut state.backend;
    if !backend.active || backend.frame_pending {
        return Ok(());
    }

    let output_scale = state.output.current_scale().fractional_scale();
    let mut cursor_elements = Vec::new();
    if cursor_visible {
        // DRM elements composite in reverse order, so put the fallback before the client cursor.
        let pointer_location = state
            .pointer
            .current_location()
            .to_physical_precise_round(output_scale);
        for (offset, buffer) in &state.named_cursor_parts {
            let location = pointer_location + offset.to_physical_precise_round(output_scale);
            cursor_elements.push(DrmRenderElement::CursorShape(
                SolidColorRenderElement::from_buffer(
                    buffer,
                    location,
                    output_scale,
                    1.0,
                    Kind::Cursor,
                ),
            ));
        }
    }
    if let Some((surface, location)) = cursor {
        let cursor_location = location.to_physical_precise_round(output_scale);
        cursor_elements.extend(render_elements_from_surface_tree::<_, DrmRenderElement>(
            &mut backend.renderer,
            &surface,
            cursor_location,
            output_scale,
            1.0,
            Kind::Cursor,
        ));
    }
    let space_elements =
        space_render_elements(&mut backend.renderer, [&state.space], &state.output, 1.0)?
            .into_iter()
            .map(DrmRenderElement::Space)
            .collect::<Vec<_>>();
    let elements = compose_render_elements(cursor_elements, space_elements);
    let frame_result = backend.output.render_frame(
        &mut backend.renderer,
        &elements,
        [0.055, 0.075, 0.105, 1.0],
        FrameFlags::empty(),
    )?;
    let screenshot_path = state.pending_screenshot.take();
    let capture_requested = screenshot_path.is_some() || !state.pending_screencopies.is_empty();
    if frame_result.is_empty && !capture_requested {
        return Ok(());
    }

    if frame_result.needs_sync() || capture_requested {
        if let PrimaryPlaneElement::Swapchain(element) = &frame_result.primary_element {
            element.sync.wait()?;
        }
    }

    let capture = if capture_requested {
        let capture_result = (|| {
            let PrimaryPlaneElement::Swapchain(element) = &frame_result.primary_element else {
                return Err("DRM screencopy frame was not composited.".into());
            };
            let dmabuf = element.buffer().export()?;
            let size = dmabuf.size();
            let texture = backend.renderer.import_dmabuf(&dmabuf, None)?;
            let mapping = backend.renderer.copy_texture(
                &texture,
                Rectangle::from_size(size),
                Fourcc::Abgr8888,
            )?;
            Ok::<_, Box<dyn Error>>((size, mapping))
        })();
        match capture_result {
            Ok((size, mapping)) => Some((screenshot_path, size, mapping)),
            Err(error) => {
                if let Some(path) = screenshot_path {
                    let _ = fs::remove_file(path);
                }
                warn!("Could not capture Smithay DRM output: {error}");
                fail_pending_screencopies(&mut state.pending_screencopies);
                None
            }
        }
    } else {
        None
    };

    if !frame_result.is_empty {
        backend.output.queue_frame(())?;
        backend.frame_pending = true;
    }

    if !frame_result.is_empty {
        let output = state.output.clone();
        for window in state.space.elements() {
            window.send_frame(
                &output,
                frame_time,
                Some(Duration::from_millis(16)),
                |_, _| Some(output.clone()),
            );
        }
    }

    drop(frame_result);
    if let Some((path, size, mapping)) = capture {
        complete_screencopy_requests(
            &mut backend.renderer,
            &mapping,
            size,
            &mut state.pending_screencopies,
        );
        if let Some(path) = path {
            if let Err(error) = write_renderer_frame(&mut backend.renderer, &mapping, size, &path) {
                let _ = fs::remove_file(&path);
                warn!("Could not publish Smithay DRM screenshot: {error}");
            }
        }
    }

    Ok(())
}

#[cfg(feature = "drm")]
fn run_drm(timeout: Option<Duration>, launch_mode: DrmLaunchMode) -> Result<(), Box<dyn Error>> {
    require_dedicated_tty(launch_mode)?;
    let (mut event_loop, display_handle, socket_name) = create_wayland_loop()?;
    let loop_handle = event_loop.handle();
    let startup = create_drm_backend(&display_handle, launch_mode)?;
    let seat_name = startup.backend._session.seat();
    let (mut state, _ipc_socket_cleanup) = create_state(
        GraphicsBackend::Drm(startup.backend),
        startup.output,
        &display_handle,
        &loop_handle,
        &socket_name,
        &seat_name,
    )?;
    if !start_xwayland_if_available(&display_handle, &loop_handle) {
        state.spawn_nested_shell(None)?;
    }

    let input_token = loop_handle.insert_source(
        LibinputInputBackend::new(startup.input_context.clone()),
        |event, _, state| {
            if let InputEvent::DeviceAdded { device } = &event {
                let mut device = device.clone();
                configure_libinput_device(&mut device);
            }
            state.handle_input(event);
        },
    )?;
    let mut input_context = startup.input_context;
    let session_token =
        loop_handle.insert_source(startup.session_notifier, move |event, _, state| {
            #[cfg(feature = "nested-winit")]
            let GraphicsBackend::Drm(backend) = &mut state.backend
            else {
                return;
            };
            #[cfg(not(feature = "nested-winit"))]
            let GraphicsBackend::Drm(backend) = &mut state.backend;
            match event {
                SessionEvent::PauseSession => {
                    input_context.suspend();
                    backend.output_manager.pause();
                    backend.active = false;
                    backend.frame_pending = false;
                    info!("libseat paused the DRM session; rendering and input are suspended.");
                }
                SessionEvent::ActivateSession => {
                    if let Err(error) = input_context.resume() {
                        warn!("Could not resume libinput after VT activation: {error:?}");
                    }
                    match backend.output_manager.activate(false) {
                        Ok(()) => {
                            backend.active = true;
                            backend.frame_pending = false;
                            info!("libseat activated the DRM session; rendering resumed.");
                        }
                        Err(error) => {
                            backend.active = false;
                            warn!("Could not reactivate the DRM output: {error}");
                        }
                    }
                }
            }
        })?;
    let device_token =
        loop_handle.insert_source(startup.device_notifier, |event, _, state| match event {
            DrmEvent::VBlank(crtc) => {
                #[cfg(feature = "nested-winit")]
                let GraphicsBackend::Drm(backend) = &mut state.backend
                else {
                    return;
                };
                #[cfg(not(feature = "nested-winit"))]
                let GraphicsBackend::Drm(backend) = &mut state.backend;
                if crtc == backend.output.crtc() {
                    if let Err(error) = backend.output.frame_submitted() {
                        backend.frame_pending = false;
                        warn!("Could not release the completed DRM frame: {error}");
                    } else {
                        backend.frame_pending = false;
                    }
                }
            }
            DrmEvent::Error(error) => warn!("DRM device event failed: {error}"),
        })?;

    let shutdown = Arc::new(AtomicBool::new(false));
    signal_flag::register(SIGINT, Arc::clone(&shutdown))?;
    signal_flag::register(SIGTERM, Arc::clone(&shutdown))?;
    match timeout {
        Some(timeout) => info!(
            "DRM Wayland socket ready: {socket_name}. Test run is bounded to {} seconds.",
            timeout.as_secs()
        ),
        None => info!(
            "Persistent DRM Wayland session ready on tty{}: {socket_name}.",
            std::env::var("XDG_VTNR").unwrap_or_else(|_| "?".into())
        ),
    }
    let started = Instant::now();
    let run_result = (|| -> Result<(), Box<dyn Error>> {
        while !shutdown.load(Ordering::Relaxed)
            && !state.exit_requested
            && timeout.map_or(true, |limit| started.elapsed() < limit)
        {
            event_loop.dispatch(Some(Duration::from_millis(8)), &mut state)?;
            state.space.refresh();
            state.popup_manager.cleanup();
            render_drm_frame(&mut state, started.elapsed())?;
            state.display_handle.flush_clients()?;
        }
        Ok(())
    })();

    let shell_shutdown_result = if let Some(child) = state.shell_child.as_mut() {
        (|| -> Result<(), Box<dyn Error>> {
            if child.try_wait()?.is_none() {
                child.kill()?;
            }
            let _ = child.wait()?;
            Ok(())
        })()
    } else {
        Ok(())
    };
    if timeout.is_none() {
        info!("Persistent DRM session is shutting down.");
    }
    loop_handle.remove(device_token);
    loop_handle.remove(input_token);
    #[cfg(feature = "nested-winit")]
    let (mut session, device_fd) = match &mut state.backend {
        GraphicsBackend::Drm(backend) => {
            backend.output_manager.pause();
            (backend._session.clone(), backend.device_fd.clone())
        }
        GraphicsBackend::Winit(_) => {
            return Err("The DRM runner lost ownership of its DRM backend.".into());
        }
    };
    #[cfg(not(feature = "nested-winit"))]
    let (mut session, device_fd) = {
        let GraphicsBackend::Drm(backend) = &mut state.backend;
        backend.output_manager.pause();
        (backend._session.clone(), backend.device_fd.clone())
    };
    drop(state);
    let device_fd = {
        let owned_device = device_fd.device_fd();
        drop(device_fd);
        owned_device
    };
    let close_result = (|| -> Result<(), Box<dyn Error>> {
        let device_fd = device_fd
            .try_into()
            .map_err(|_| io::Error::other("DRM device is still referenced during shutdown."))?;
        session.close(device_fd)?;
        Ok(())
    })();
    loop_handle.remove(session_token);
    shell_shutdown_result?;
    close_result?;
    run_result?;
    info!("DRM session ended; compositor resources are released.");
    Ok(())
}

enum RunMode {
    Winit,
    Drm {
        timeout: Option<Duration>,
        launch_mode: DrmLaunchMode,
    },
    Help,
}

const MAX_DRM_TIMEOUT_SECONDS: u64 = 5 * 60 * 60;

fn parse_run_mode(args: &[String]) -> Result<RunMode, Box<dyn Error>> {
    if args.is_empty() {
        return Ok(RunMode::Help);
    }

    let mut backend = None;
    let mut timeout_secs = None;
    let mut login_session = false;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--help" | "-h" if args.len() == 1 => return Ok(RunMode::Help),
            "--backend" if backend.is_none() && index + 1 < args.len() => {
                backend = Some(args[index + 1].as_str());
                index += 2;
            }
            "--timeout-seconds" if timeout_secs.is_none() && index + 1 < args.len() => {
                let seconds: u64 = args[index + 1].parse()?;
                if !(1..=MAX_DRM_TIMEOUT_SECONDS).contains(&seconds) {
                    return Err(format!(
                        "DRM timeout must be between 1 and {MAX_DRM_TIMEOUT_SECONDS} seconds."
                    )
                    .into());
                }
                timeout_secs = Some(seconds);
                index += 2;
            }
            "--session" if !login_session => {
                login_session = true;
                index += 1;
            }
            option => return Err(format!("Unknown or incomplete option: {option}").into()),
        }
    }

    match (backend.unwrap_or("drm"), timeout_secs, login_session) {
        ("winit", None, false) => Ok(RunMode::Winit),
        ("winit", Some(_), _) => Err("--timeout-seconds is only valid with --backend drm.".into()),
        ("winit", None, true) => Err("--session is only valid with --backend drm.".into()),
        ("drm", Some(seconds), false) => Ok(RunMode::Drm {
            timeout: Some(Duration::from_secs(seconds)),
            launch_mode: DrmLaunchMode::BoundedTest,
        }),
        ("drm", None, true) => Ok(RunMode::Drm {
            timeout: None,
            launch_mode: DrmLaunchMode::LoginSession,
        }),
        ("drm", Some(_), true) => {
            Err("--session and --timeout-seconds cannot be used together.".into())
        }
        ("drm", None, false) => {
            Err(format!(
                "The DRM backend requires either --timeout-seconds (1-{MAX_DRM_TIMEOUT_SECONDS}) or --session."
            )
            .into())
        }
        (name, _, _) => Err(format!("Unknown compositor backend: {name}").into()),
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    tracing_subscriber::fmt().with_target(false).init();
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    match parse_run_mode(&args)? {
        RunMode::Winit => {
            #[cfg(feature = "nested-winit")]
            {
                run_winit()
            }
            #[cfg(not(feature = "nested-winit"))]
            {
                Err("The nested Winit backend is not enabled; rebuild with --features nested-winit.".into())
            }
        }
        RunMode::Drm {
            timeout,
            launch_mode,
        } => {
            #[cfg(feature = "drm")]
            {
                run_drm(timeout, launch_mode)
            }
            #[cfg(not(feature = "drm"))]
            {
                let _ = (timeout, launch_mode);
                Err("The DRM backend is not enabled; rebuild with --features drm.".into())
            }
        }
        RunMode::Help => {
            let drm_support = if cfg!(feature = "drm") {
                "enabled"
            } else {
                "disabled"
            };
            let nested_winit_support = if cfg!(feature = "nested-winit") {
                "enabled"
            } else {
                "disabled"
            };
            println!(
                "Usage: flowork-compositor [--backend winit]\n       flowork-compositor --backend drm --timeout-seconds <1-{MAX_DRM_TIMEOUT_SECONDS}>\n       flowork-compositor --backend drm --session\n\nThe nested Winit backend is a development feature. Enable it with --features nested-winit. Bounded DRM tests require an interactive active tty1 or tty3; persistent DRM sessions require the direct local login on tty1 or tty3.\nCompiled DRM backend: {drm_support}\nNested Winit backend: {nested_winit_support}"
            );
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "xwayland-compat")]
    use std::os::unix::ffi::OsStrExt;

    #[test]
    fn mru_switcher_cycles_forward_and_backward() {
        assert_eq!(next_mru_index(0, 3, false), Some(1));
        assert_eq!(next_mru_index(2, 3, false), Some(0));
        assert_eq!(next_mru_index(0, 3, true), Some(2));
        assert_eq!(next_mru_index(2, 3, true), Some(1));
        assert_eq!(next_mru_index(0, 1, false), None);
        assert_eq!(next_mru_index(3, 3, false), None);
    }

    #[test]
    fn foreign_toplevel_states_encode_each_enabled_state() {
        let states = foreign_toplevel_state_bytes(true, false, true, true);
        let decoded = states
            .chunks_exact(4)
            .map(|bytes| u32::from_ne_bytes(bytes.try_into().expect("state has four bytes")))
            .collect::<Vec<_>>();
        assert_eq!(
            decoded,
            vec![
                zwlr_foreign_toplevel_handle_v1::State::Maximized as u32,
                zwlr_foreign_toplevel_handle_v1::State::Activated as u32,
                zwlr_foreign_toplevel_handle_v1::State::Fullscreen as u32,
            ]
        );
        assert!(states.chunks_exact(4).remainder().is_empty());
    }

    #[test]
    #[cfg(feature = "drm")]
    fn bounded_drm_tests_only_allow_active_tty1_or_tty3() {
        assert!(is_expected_bounded_test_terminal("tty1", "tty1\n"));
        assert!(is_expected_bounded_test_terminal("tty3", "tty3\n"));
        assert!(!is_expected_bounded_test_terminal("tty2", "tty2\n"));
        assert!(!is_expected_bounded_test_terminal("tty1", "tty7\n"));
    }

    #[test]
    fn persistent_drm_session_supports_only_tty1_and_tty3() {
        assert_eq!(persistent_session_terminal("1"), Some("tty1"));
        assert_eq!(persistent_session_terminal("3"), Some("tty3"));
        assert_eq!(persistent_session_terminal("2"), None);
        assert_eq!(persistent_session_terminal("7"), None);
    }

    #[test]
    #[cfg(feature = "drm")]
    fn parses_libinput_and_keyboard_configuration_settings() {
        assert_eq!(
            ["1", "true", "yes", "on"].map(parse_input_bool),
            [Some(true); 4]
        );
        assert_eq!(
            ["0", "false", "no", "off"].map(parse_input_bool),
            [Some(false); 4]
        );
        assert_eq!(parse_input_bool("  YeS  "), Some(true));
        assert_eq!(parse_input_bool(" OFF "), Some(false));
        assert_eq!(parse_input_bool("sometimes"), None);
        assert_eq!(parse_input_i32("0", 0, 1000), Some(0));
        assert_eq!(parse_input_i32("1000", 0, 1000), Some(1000));
        assert_eq!(parse_input_i32(" 30 ", 0, 1000), Some(30));
        assert_eq!(parse_input_i32("-1", 0, 1000), None);
        assert_eq!(parse_input_i32("1001", 0, 1000), None);
        assert_eq!(parse_input_i32("not-a-number", 0, 1000), None);
        assert_eq!(parse_scroll_method("none"), Some(ScrollMethod::NoScroll));
        assert_eq!(
            parse_scroll_method("two-finger"),
            Some(ScrollMethod::TwoFinger)
        );
        assert_eq!(parse_scroll_method("edge"), Some(ScrollMethod::Edge));
        assert_eq!(
            parse_scroll_method("button"),
            Some(ScrollMethod::OnButtonDown)
        );
        assert_eq!(parse_scroll_method("invalid"), None);
        assert_eq!(parse_pointer_accel_speed("-1"), Some(-1.0));
        assert_eq!(parse_pointer_accel_speed("1"), Some(1.0));
        assert_eq!(parse_pointer_accel_speed(" 0.25 "), Some(0.25));
        assert_eq!(parse_pointer_accel_speed("-1.01"), None);
        assert_eq!(parse_pointer_accel_speed("NaN"), None);
        assert_eq!(
            parse_pointer_accel_profile("FLAT"),
            Some(AccelProfile::Flat)
        );
        assert_eq!(
            parse_pointer_accel_profile(" Adaptive "),
            Some(AccelProfile::Adaptive)
        );
        assert_eq!(parse_pointer_accel_profile("custom"), None);
    }

    #[test]
    fn screenshots_are_published_only_after_png_encoding_finishes() {
        let directory = std::env::temp_dir().join(format!(
            "flowork-screenshot-atomic-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("system clock should be after Unix epoch")
                .as_nanos()
        ));
        fs::create_dir(&directory).expect("temporary test directory should be created");

        let path = directory.join("capture.png");
        let pixels = [255, 0, 0, 255];
        write_png_atomically(1, 1, &pixels, &path)
            .expect("PNG screenshot should be written atomically");

        assert!(path.is_file());
        assert!(!path.with_extension("png.partial").exists());
        let decoder = png::Decoder::new(BufReader::new(
            fs::File::open(&path).expect("screenshot should open"),
        ));
        let mut reader = decoder.read_info().expect("PNG should be complete");
        let mut decoded = vec![
            0;
            reader
                .output_buffer_size()
                .expect("PNG output buffer size should be known")
        ];
        let frame = reader
            .next_frame(&mut decoded)
            .expect("PNG pixels should be readable");
        assert_eq!(&decoded[..frame.buffer_size()], pixels);

        fs::remove_dir_all(directory).expect("temporary test directory should be removed");
    }

    #[test]
    fn screencopy_regions_are_clipped_and_scaled() {
        let output_size = Size::<i32, Buffer>::from((1600, 900));
        assert_eq!(
            screencopy_region(output_size, 1.0, None),
            Some(Rectangle::new((0, 0).into(), (1600, 900).into()))
        );
        assert_eq!(
            screencopy_region(output_size, 2.0, Some((100, 50, 200, 100))),
            Some(Rectangle::new((200, 100).into(), (400, 200).into()))
        );
        assert_eq!(
            screencopy_region(output_size, 1.0, Some((-10, 20, 50, 30))),
            Some(Rectangle::new((0, 20).into(), (40, 30).into()))
        );
        assert_eq!(
            screencopy_region(output_size, 1.0, Some((1600, 0, 1, 1))),
            None
        );
        assert_eq!(
            screencopy_region(output_size, 1.0, Some((0, 0, 0, 10))),
            None
        );
    }

    #[test]
    fn screencopy_writes_rgba_pixels_as_wayland_shm_argb() {
        let pixels = [1, 2, 3, 4, 5, 6, 7, 8];
        let mut destination = [0; 16];
        let region = Rectangle::new((0, 0).into(), (2, 1).into());
        let data = BufferData {
            offset: 4,
            width: 2,
            height: 1,
            stride: 12,
            format: wl_shm::Format::Argb8888,
        };

        copy_rgba_region_to_shm(
            &pixels,
            Size::<i32, Buffer>::from((2, 1)),
            region,
            destination.as_mut_ptr(),
            destination.len(),
            data,
        )
        .expect("valid ARGB8888 shm buffer should receive the frame");

        assert_eq!(
            destination,
            [0, 0, 0, 0, 3, 2, 1, 4, 7, 6, 5, 8, 0, 0, 0, 0]
        );
    }

    #[test]
    fn screencopy_xrgb_alpha_is_opaque_and_invalid_stride_is_rejected() {
        let pixels = [1, 2, 3, 4];
        let region = Rectangle::new((0, 0).into(), (1, 1).into());
        let mut destination = [0; 4];
        let data = BufferData {
            offset: 0,
            width: 1,
            height: 1,
            stride: 4,
            format: wl_shm::Format::Xrgb8888,
        };
        copy_rgba_region_to_shm(
            &pixels,
            Size::<i32, Buffer>::from((1, 1)),
            region,
            destination.as_mut_ptr(),
            destination.len(),
            data,
        )
        .expect("valid XRGB8888 shm buffer should receive the frame");
        assert_eq!(destination, [3, 2, 1, 0xff]);

        let invalid = BufferData { stride: 3, ..data };
        assert!(copy_rgba_region_to_shm(
            &pixels,
            Size::<i32, Buffer>::from((1, 1)),
            region,
            destination.as_mut_ptr(),
            destination.len(),
            invalid,
        )
        .is_err());
    }

    #[test]
    fn nested_ipc_accepts_logout_without_arguments() {
        assert!(matches!(
            parse_nested_ipc_request("logout"),
            NestedIpcRequest::Logout
        ));
        assert!(matches!(
            parse_nested_ipc_request("logout\t1"),
            NestedIpcRequest::Invalid
        ));
        assert!(matches!(
            parse_nested_ipc_request("restart"),
            NestedIpcRequest::Restart
        ));
        assert!(matches!(
            parse_nested_ipc_request("restart\t1"),
            NestedIpcRequest::Invalid
        ));
        assert!(matches!(
            parse_nested_ipc_request("focus\t7"),
            NestedIpcRequest::Focus("7")
        ));
        assert!(matches!(
            parse_nested_ipc_request("minimize\t7"),
            NestedIpcRequest::Minimize("7")
        ));
        assert!(matches!(
            parse_nested_ipc_request("toggle-maximize\t7"),
            NestedIpcRequest::ToggleMaximize("7")
        ));
        assert!(matches!(
            parse_nested_ipc_request("toggle-fullscreen\t7"),
            NestedIpcRequest::ToggleFullscreen("7")
        ));
        assert!(matches!(
            parse_nested_ipc_request("toggle-fullscreen\t7\tbad"),
            NestedIpcRequest::Invalid
        ));
        assert!(matches!(
            parse_nested_ipc_request("capture"),
            NestedIpcRequest::Capture
        ));
        assert!(matches!(
            parse_nested_ipc_request("capture\t/tmp/output.png"),
            NestedIpcRequest::Invalid
        ));
        assert!(matches!(
            parse_nested_ipc_request("header-menu\topen"),
            NestedIpcRequest::HeaderMenu(true)
        ));
        assert!(matches!(
            parse_nested_ipc_request("header-menu\tclosed"),
            NestedIpcRequest::HeaderMenu(false)
        ));
        assert!(matches!(
            parse_nested_ipc_request("header-menu\ttrue"),
            NestedIpcRequest::Invalid
        ));
    }

    #[test]
    fn header_input_region_tracks_menu_visibility() {
        assert_eq!(header_input_height(false), 112.0);
        assert_eq!(header_input_height(true), 244.0);
    }

    #[test]
    fn drm_is_the_only_default_runtime_backend() {
        assert!(matches!(parse_run_mode(&[]), Ok(RunMode::Help)));
        assert!(matches!(
            parse_run_mode(&["--session".into()]),
            Ok(RunMode::Drm {
                timeout: None,
                launch_mode: DrmLaunchMode::LoginSession,
            })
        ));
        assert!(matches!(
            parse_run_mode(&["--backend".into(), "winit".into()]),
            Ok(RunMode::Winit)
        ));
    }

    #[cfg(feature = "xwayland-compat")]
    #[test]
    fn missing_or_non_executable_xwayland_is_not_reported_as_available() {
        let directory = std::env::temp_dir().join(format!(
            "flowork-xwayland-path-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("system clock should be after Unix epoch")
                .as_nanos()
        ));
        fs::create_dir(&directory).expect("temporary test directory should be created");

        let path = std::ffi::OsStr::from_bytes(directory.as_os_str().as_bytes());
        assert!(!xwayland_executable_available_in(Some(path)));

        let executable = directory.join("Xwayland");
        fs::write(&executable, b"test").expect("test executable should be created");
        assert!(!xwayland_executable_available_in(Some(path)));

        fs::set_permissions(&executable, fs::Permissions::from_mode(0o755))
            .expect("test executable should be made executable");
        assert!(xwayland_executable_available_in(Some(path)));
        assert!(!xwayland_executable_available_in(None));

        fs::remove_dir_all(directory).expect("temporary test directory should be removed");
    }

    #[cfg(feature = "xwayland-compat")]
    #[test]
    fn xwayland_compatibility_requires_explicit_opt_in() {
        assert!(!xwayland_compatibility_enabled_in(None));
        assert!(!xwayland_compatibility_enabled_in(Some(
            std::ffi::OsStr::new("0")
        )));
        assert!(!xwayland_compatibility_enabled_in(Some(
            std::ffi::OsStr::new("true")
        )));
        assert!(xwayland_compatibility_enabled_in(Some(
            std::ffi::OsStr::new("1")
        )));
    }

    #[test]
    fn mrflow_cli_shortcut_requires_control_and_m_key() {
        assert!(is_mrflow_cli_shortcut(
            Some(Keysym::from(keysyms::KEY_m)),
            true
        ));
        assert!(is_mrflow_cli_shortcut(
            Some(Keysym::from(keysyms::KEY_M)),
            true
        ));
        assert!(!is_mrflow_cli_shortcut(
            Some(Keysym::from(keysyms::KEY_m)),
            false
        ));
        assert!(!is_mrflow_cli_shortcut(
            Some(Keysym::from(keysyms::KEY_a)),
            true
        ));
        assert!(!is_mrflow_cli_shortcut(None, true));
    }

    #[test]
    fn nested_wayland_clients_use_private_wayland_and_drop_host_display() {
        let mut command = Command::new("env");
        command
            .env("DISPLAY", ":host")
            .env("WAYLAND_DISPLAY", "wayland-host");
        configure_nested_wayland_client(&mut command, "wayland-flowork");

        let output = command.output().expect("env command should launch");
        assert!(output.status.success());
        let environment = String::from_utf8(output.stdout).expect("env output is UTF-8");
        assert!(environment
            .lines()
            .any(|entry| entry == "WAYLAND_DISPLAY=wayland-flowork"));
        assert!(!environment
            .lines()
            .any(|entry| entry.starts_with("DISPLAY=")));
    }

    #[test]
    fn drm_supports_bounded_tests_and_a_guarded_login_session() {
        assert!(matches!(
            parse_run_mode(&[
                "--backend".into(),
                "drm".into(),
                "--timeout-seconds".into(),
                "45".into(),
            ]),
            Ok(RunMode::Drm {
                timeout: Some(timeout),
                launch_mode: DrmLaunchMode::BoundedTest
            }) if timeout == Duration::from_secs(45)
        ));
        assert!(matches!(
            parse_run_mode(&[
                "--backend".into(),
                "drm".into(),
                "--timeout-seconds".into(),
                "60".into(),
            ]),
            Ok(RunMode::Drm {
                timeout: Some(timeout),
                launch_mode: DrmLaunchMode::BoundedTest
            }) if timeout == Duration::from_secs(60)
        ));
        assert!(matches!(
            parse_run_mode(&[
                "--backend".into(),
                "drm".into(),
                "--timeout-seconds".into(),
                "120".into(),
            ]),
            Ok(RunMode::Drm {
                timeout: Some(timeout),
                launch_mode: DrmLaunchMode::BoundedTest
            }) if timeout == Duration::from_secs(120)
        ));
        assert!(matches!(
            parse_run_mode(&[
                "--backend".into(),
                "drm".into(),
                "--timeout-seconds".into(),
                "900".into(),
            ]),
            Ok(RunMode::Drm {
                timeout: Some(timeout),
                launch_mode: DrmLaunchMode::BoundedTest
            }) if timeout == Duration::from_secs(900)
        ));
        assert!(matches!(
            parse_run_mode(&[
                "--backend".into(),
                "drm".into(),
                "--timeout-seconds".into(),
                "18000".into(),
            ]),
            Ok(RunMode::Drm {
                timeout: Some(timeout),
                launch_mode: DrmLaunchMode::BoundedTest
            }) if timeout == Duration::from_secs(18000)
        ));
        assert!(matches!(
            parse_run_mode(&["--backend".into(), "drm".into(), "--session".into(),]),
            Ok(RunMode::Drm {
                timeout: None,
                launch_mode: DrmLaunchMode::LoginSession
            })
        ));
        assert!(parse_run_mode(&["--backend".into(), "drm".into()]).is_err());
        assert!(parse_run_mode(&[
            "--backend".into(),
            "drm".into(),
            "--session".into(),
            "--timeout-seconds".into(),
            "45".into(),
        ])
        .is_err());
        assert!(matches!(
            parse_run_mode(&["--session".into()]),
            Ok(RunMode::Drm {
                timeout: None,
                launch_mode: DrmLaunchMode::LoginSession,
            })
        ));
        assert!(parse_run_mode(&[
            "--backend".into(),
            "drm".into(),
            "--timeout-seconds".into(),
            "0".into(),
        ])
        .is_err());
        assert!(parse_run_mode(&[
            "--backend".into(),
            "drm".into(),
            "--timeout-seconds".into(),
            "18001".into(),
        ])
        .is_err());
    }

    #[test]
    #[cfg(feature = "drm")]
    fn persistent_drm_only_accepts_direct_tty_or_wayland_session_leaders() {
        assert!(process_matches_login_session("tty", 180072, 180072, 180184));
        assert!(process_matches_login_session("wayland", 949, 928, 949));
        assert!(!process_matches_login_session("tty", 949, 928, 180184));
        assert!(!process_matches_login_session("wayland", 949, 928, 1168));
        assert!(!process_matches_login_session("x11", 949, 928, 949));
    }

    #[test]
    fn resizing_top_left_keeps_the_opposite_corner_fixed() {
        let initial_location = (100, 120).into();
        let initial_size = (400, 300).into();
        let (location, size) = resized_window_geometry(
            initial_location,
            initial_size,
            (50, 25).into(),
            xdg_toplevel::ResizeEdge::TopLeft,
            (0, 0).into(),
            (0, 0).into(),
        );

        assert_eq!(location, (150, 145).into());
        assert_eq!(size, (350, 275).into());
        assert_eq!(location.x + size.w, initial_location.x + initial_size.w);
        assert_eq!(location.y + size.h, initial_location.y + initial_size.h);
    }

    #[test]
    fn resizing_clamps_to_the_minimum_without_moving_the_fixed_edge() {
        let initial_location = (100, 120).into();
        let initial_size = (300, 240).into();
        let (location, size) = resized_window_geometry(
            initial_location,
            initial_size,
            (500, 0).into(),
            xdg_toplevel::ResizeEdge::Left,
            (0, 0).into(),
            (0, 0).into(),
        );

        assert_eq!(size.w, 64);
        assert_eq!(location.x + size.w, initial_location.x + initial_size.w);
    }

    #[test]
    fn resizing_respects_client_min_and_max_hints_per_axis() {
        let initial_location = (100, 120).into();
        let initial_size = (150, 120).into();
        let min_size = (180, 90).into();
        let max_size = (220, 170).into();

        let (min_location, min_clamped_size) = resized_window_geometry(
            initial_location,
            initial_size,
            (100, 100).into(),
            xdg_toplevel::ResizeEdge::TopLeft,
            min_size,
            max_size,
        );
        assert_eq!(min_clamped_size, (180, 90).into());
        assert_eq!(
            min_location.x + min_clamped_size.w,
            initial_location.x + initial_size.w
        );
        assert_eq!(
            min_location.y + min_clamped_size.h,
            initial_location.y + initial_size.h
        );

        let (max_location, max_clamped_size) = resized_window_geometry(
            initial_location,
            initial_size,
            (-200, -200).into(),
            xdg_toplevel::ResizeEdge::TopLeft,
            min_size,
            max_size,
        );
        assert_eq!(max_clamped_size, (220, 170).into());
        assert_eq!(
            max_location.x + max_clamped_size.w,
            initial_location.x + initial_size.w
        );
        assert_eq!(
            max_location.y + max_clamped_size.h,
            initial_location.y + initial_size.h
        );
        assert_eq!(
            constrain_window_size((1012, 757), min_size, max_size),
            (220, 170).into()
        );
    }

    #[test]
    fn initial_window_size_respects_client_max_hints() {
        assert_eq!(
            constrain_window_size((1012, 757), (320, 240).into(), (1200, 650).into()),
            (1012, 650).into()
        );
    }

    #[test]
    fn application_work_area_fills_the_output_below_the_top_panel() {
        let output = Rectangle::new((0, 0).into(), (1920, 1080).into());

        assert_eq!(
            application_work_area(output),
            Rectangle::new((0, TOP_PANEL_HEIGHT).into(), (1920, 1030).into())
        );
    }

    #[test]
    fn application_work_area_preserves_output_origin_and_nonzero_height() {
        let offset_output = Rectangle::new((200, 30).into(), (1280, 720).into());
        assert_eq!(
            application_work_area(offset_output),
            Rectangle::new((200, 80).into(), (1280, 670).into())
        );

        let short_output = Rectangle::new((0, 0).into(), (800, 20).into());
        assert_eq!(
            application_work_area(short_output),
            Rectangle::new((0, 19).into(), (800, 1).into())
        );
    }

    #[test]
    fn undersized_windows_are_centered_inside_the_work_area() {
        let work_area = Rectangle::new((80, 50).into(), (1280, 670).into());
        assert_eq!(
            centered_window_location(work_area, (800, 500).into()),
            (320, 135).into()
        );
    }

    #[test]
    fn oversized_windows_are_pinned_to_the_work_area_origin() {
        let work_area = Rectangle::new((80, 50).into(), (1280, 670).into());
        assert_eq!(
            centered_window_location(work_area, (1600, 900).into()),
            work_area.loc
        );
    }

    #[test]
    #[cfg(feature = "xwayland-compat")]
    fn popup_and_override_redirect_locations_stay_inside_the_work_area() {
        let work_area = Rectangle::new((80, 50).into(), (1280, 670).into());
        assert_eq!(
            clamp_window_location(work_area, (-40, -20).into(), (200, 100).into()),
            work_area.loc
        );
        assert_eq!(
            clamp_window_location(work_area, (3000, 2000).into(), (200, 100).into()),
            (1160, 620).into()
        );
        assert_eq!(
            clamp_window_location(work_area, (3000, 2000).into(), (1400, 900).into()),
            work_area.loc
        );
    }

    #[test]
    fn clamping_pointer_location_stays_within_output_geometry() {
        let output_geometry = Rectangle::new((0, 0).into(), (2560, 1080).into());
        let current = (2550.0, 1070.0).into();
        let delta = (50.0, 50.0).into();

        let clamped = clamp_pointer_location(current, delta, output_geometry);
        assert_eq!(clamped, (2559.0, 1079.0).into());
        assert!(output_geometry.contains(clamped.to_i32_round()));
    }

    #[test]
    #[cfg(feature = "drm")]
    fn compose_render_elements_places_cursor_in_front_of_space_elements() {
        let cursor_elements = vec!["cursor_part_1", "cursor_part_2"];
        let space_elements = vec!["desktop_background", "app_window"];

        let composed = compose_render_elements(cursor_elements, space_elements);
        assert_eq!(
            composed,
            vec![
                "cursor_part_1",
                "cursor_part_2",
                "desktop_background",
                "app_window"
            ]
        );
        assert_eq!(composed.first(), Some(&"cursor_part_1"));
    }
}
