pub mod brightness;

use std::{
    sync::mpsc::{self, Receiver, Sender},
    thread,
};

use tokio::sync::mpsc::{self as async_mpsc, UnboundedSender};
use zbus::{zvariant::OwnedObjectPath, Connection};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BusStatus {
    pub system_bus: Result<(), String>,
    pub session_bus: Result<(), String>,
}

impl BusStatus {
    pub fn label(&self) -> String {
        format!(
            "system: {}; session: {}",
            bus_result_label(&self.system_bus),
            bus_result_label(&self.session_bus)
        )
    }
}

#[derive(Debug)]
enum ServiceCommand {
    RefreshBusStatus,
    RequestPowerAction(PowerAction),
    SetBrightness { device: String, value: u32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PowerAction {
    Reboot,
    PowerOff,
    Suspend,
    LogOut,
}

impl PowerAction {
    fn parse(action: &str) -> Result<Self, String> {
        match action {
            "restart" => Ok(Self::Reboot),
            "shutdown" => Ok(Self::PowerOff),
            "suspend" => Ok(Self::Suspend),
            "logout" => Ok(Self::LogOut),
            _ => Err(format!("Unsupported power action: {action}")),
        }
    }

    fn method(self) -> Option<&'static str> {
        match self {
            Self::Reboot => Some("Reboot"),
            Self::PowerOff => Some("PowerOff"),
            Self::Suspend => Some("Suspend"),
            Self::LogOut => None,
        }
    }
}

#[derive(Debug)]
pub enum ServiceEvent {
    BusStatus(BusStatus),
    PowerActionFinished(Result<(), String>),
    BrightnessActionFinished(Result<(), String>),
}

#[derive(Clone)]
pub struct ServiceCommandSender {
    sender: UnboundedSender<ServiceCommand>,
}

impl ServiceCommandSender {
    pub fn refresh_bus_status(&self) -> Result<(), String> {
        self.sender
            .send(ServiceCommand::RefreshBusStatus)
            .map_err(|error| format!("system service runtime is unavailable: {error}"))
    }

    pub fn request_power_action(&self, action: &str) -> Result<(), String> {
        let action = PowerAction::parse(action)?;
        self.sender
            .send(ServiceCommand::RequestPowerAction(action))
            .map_err(|error| format!("system service runtime is unavailable: {error}"))
    }

    pub fn set_brightness(&self, device: &str, percent: u32, maximum: u32) -> Result<(), String> {
        let value = brightness::brightness_from_percent(percent, maximum)
            .map_err(|error| error.to_string())?;
        if device.is_empty() || device.contains('/') {
            return Err("Invalid backlight device name.".to_string());
        }
        self.sender
            .send(ServiceCommand::SetBrightness {
                device: device.to_string(),
                value,
            })
            .map_err(|error| format!("system service runtime is unavailable: {error}"))
    }
}

pub struct SystemServiceBridge {
    commands: ServiceCommandSender,
    events: Option<Receiver<ServiceEvent>>,
}

impl SystemServiceBridge {
    pub fn start() -> Result<Self, String> {
        let (command_sender, mut command_receiver) =
            async_mpsc::unbounded_channel::<ServiceCommand>();
        let (event_sender, event_receiver) = mpsc::channel();
        let worker_event_sender = event_sender.clone();

        thread::Builder::new()
            .name("flowork-system-services".into())
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_multi_thread()
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => runtime,
                    Err(error) => {
                        publish_runtime_error(&worker_event_sender, error.to_string());
                        return;
                    }
                };

                runtime.block_on(async move {
                    let (system_connection, system_bus) = connect_system_bus().await;
                    let (session_connection, session_bus) = connect_session_bus().await;
                    publish_bus_status(
                        &worker_event_sender,
                        BusStatus {
                            system_bus,
                            session_bus,
                        },
                    );

                    while let Some(command) = command_receiver.recv().await {
                        match command {
                            ServiceCommand::RefreshBusStatus => {
                                publish_bus_status(
                                    &worker_event_sender,
                                    BusStatus {
                                        system_bus: availability(&system_connection),
                                        session_bus: availability(&session_connection),
                                    },
                                );
                            }
                            ServiceCommand::RequestPowerAction(action) => {
                                let result =
                                    request_logind_power_action(system_connection.as_ref(), action)
                                        .await;
                                publish_power_action_result(&worker_event_sender, result);
                            }
                            ServiceCommand::SetBrightness { device, value } => {
                                let result = request_logind_set_brightness(
                                    system_connection.as_ref(),
                                    &device,
                                    value,
                                )
                                .await;
                                publish_brightness_result(&worker_event_sender, result);
                            }
                        }
                    }
                });
            })
            .map_err(|error| format!("could not start system service runtime: {error}"))?;

        Ok(Self {
            commands: ServiceCommandSender {
                sender: command_sender,
            },
            events: Some(event_receiver),
        })
    }

    pub fn command_sender(&self) -> ServiceCommandSender {
        self.commands.clone()
    }

    pub fn take_events(&mut self) -> Option<Receiver<ServiceEvent>> {
        self.events.take()
    }
}

async fn request_logind_power_action(
    connection: Option<&Connection>,
    action: PowerAction,
) -> Result<(), String> {
    let connection = connection
        .ok_or_else(|| "Cannot perform power action: system D-Bus is unavailable.".to_string())?;
    let result = if let Some(method) = action.method() {
        connection
            .call_method(
                Some("org.freedesktop.login1"),
                "/org/freedesktop/login1",
                Some("org.freedesktop.login1.Manager"),
                method,
                &(false,),
            )
            .await
            .map(|_| ())
            .map_err(|error| format!("logind {method} request failed: {error}"))
    } else {
        let session_id = std::env::var("XDG_SESSION_ID")
            .map_err(|_| "Cannot log out: XDG_SESSION_ID is not set.".to_string())?;
        connection
            .call_method(
                Some("org.freedesktop.login1"),
                "/org/freedesktop/login1",
                Some("org.freedesktop.login1.Manager"),
                "TerminateSession",
                &(session_id.as_str(),),
            )
            .await
            .map(|_| ())
            .map_err(|error| format!("logind TerminateSession request failed: {error}"))
    };
    result
}

async fn request_logind_set_brightness(
    connection: Option<&Connection>,
    device: &str,
    value: u32,
) -> Result<(), String> {
    let connection = connection
        .ok_or_else(|| "Cannot change brightness: system D-Bus is unavailable.".to_string())?;
    let session_id = std::env::var("XDG_SESSION_ID")
        .map_err(|_| "Cannot change brightness: XDG_SESSION_ID is not set.".to_string())?;
    let reply = connection
        .call_method(
            Some("org.freedesktop.login1"),
            "/org/freedesktop/login1",
            Some("org.freedesktop.login1.Manager"),
            "GetSession",
            &(session_id.as_str(),),
        )
        .await
        .map_err(|error| format!("logind GetSession failed: {error}"))?;
    let session_path: OwnedObjectPath = reply
        .body()
        .deserialize()
        .map_err(|error| format!("Could not parse logind session path: {error}"))?;

    connection
        .call_method(
            Some("org.freedesktop.login1"),
            session_path.as_str(),
            Some("org.freedesktop.login1.Session"),
            "SetBrightness",
            &("backlight", device, value),
        )
        .await
        .map(|_| ())
        .map_err(|error| format!("logind SetBrightness failed: {error}"))
}

async fn connect_system_bus() -> (Option<Connection>, Result<(), String>) {
    match Connection::system().await {
        Ok(connection) => (Some(connection), Ok(())),
        Err(error) => {
            let message = error.to_string();
            eprintln!("[Flowork services] System D-Bus unavailable: {message}");
            (None, Err(message))
        }
    }
}

async fn connect_session_bus() -> (Option<Connection>, Result<(), String>) {
    match Connection::session().await {
        Ok(connection) => (Some(connection), Ok(())),
        Err(error) => {
            let message = error.to_string();
            eprintln!("[Flowork services] Session D-Bus unavailable: {message}");
            (None, Err(message))
        }
    }
}

fn availability(connection: &Option<Connection>) -> Result<(), String> {
    if connection.is_some() {
        Ok(())
    } else {
        Err("unavailable".into())
    }
}

fn publish_bus_status(sender: &Sender<ServiceEvent>, status: BusStatus) {
    if let Err(error) = sender.send(ServiceEvent::BusStatus(status)) {
        eprintln!("[Flowork services] Could not publish D-Bus status: {error}");
    }
}

fn publish_power_action_result(sender: &Sender<ServiceEvent>, result: Result<(), String>) {
    if let Err(error) = sender.send(ServiceEvent::PowerActionFinished(result)) {
        eprintln!("[Flowork services] Could not publish power action result: {error}");
    }
}

fn publish_brightness_result(sender: &Sender<ServiceEvent>, result: Result<(), String>) {
    if let Err(error) = sender.send(ServiceEvent::BrightnessActionFinished(result)) {
        eprintln!("[Flowork services] Could not publish brightness result: {error}");
    }
}

fn publish_runtime_error(sender: &Sender<ServiceEvent>, error: String) {
    eprintln!("[Flowork services] Could not create Tokio runtime: {error}");
    publish_bus_status(
        sender,
        BusStatus {
            system_bus: Err(format!("runtime unavailable: {error}")),
            session_bus: Err(format!("runtime unavailable: {error}")),
        },
    );
}

fn bus_result_label(result: &Result<(), String>) -> String {
    match result {
        Ok(()) => "connected".into(),
        Err(error) => format!("unavailable ({error})"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn brightness_command_converts_percentage_before_queueing() {
        let (sender, mut receiver) = async_mpsc::unbounded_channel();
        let commands = ServiceCommandSender { sender };

        commands
            .set_brightness("panel_backlight", 50, 1001)
            .expect("valid brightness request should queue");
        assert!(matches!(
            receiver.try_recv(),
            Ok(ServiceCommand::SetBrightness { device, value })
                if device == "panel_backlight" && value == 501
        ));
    }

    #[test]
    fn brightness_command_rejects_invalid_device_or_percentage() {
        let (sender, mut receiver) = async_mpsc::unbounded_channel();
        let commands = ServiceCommandSender { sender };

        assert!(commands.set_brightness("../panel", 50, 100).is_err());
        assert!(commands.set_brightness("panel", 101, 100).is_err());
        assert!(receiver.try_recv().is_err());
    }

    #[test]
    fn brightness_action_reports_missing_system_bus() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("Tokio runtime should start");
        let error = runtime
            .block_on(request_logind_set_brightness(None, "panel_backlight", 50))
            .expect_err("missing system bus must not report success");
        assert!(error.contains("system D-Bus is unavailable"));
    }

    #[test]
    fn bus_status_labels_report_each_bus_and_failure_reason() {
        let status = BusStatus {
            system_bus: Ok(()),
            session_bus: Err("address not set".into()),
        };
        assert_eq!(
            status.label(),
            "system: connected; session: unavailable (address not set)"
        );
    }

    #[test]
    fn service_runtime_publishes_bus_status_without_blocking_the_caller() {
        let mut bridge = SystemServiceBridge::start().expect("Tokio service runtime should start");
        let events = bridge
            .take_events()
            .expect("service status receiver should be available");
        let status = events
            .recv_timeout(Duration::from_secs(10))
            .expect("runtime should publish bus availability");
        assert!(matches!(status, ServiceEvent::BusStatus(status) if !status.label().is_empty()));

        bridge
            .command_sender()
            .refresh_bus_status()
            .expect("runtime should accept a refresh command");
        events
            .recv_timeout(Duration::from_secs(10))
            .expect("runtime should publish the refresh response");
    }

    #[test]
    fn power_actions_map_only_to_supported_logind_methods() {
        assert_eq!(PowerAction::parse("restart"), Ok(PowerAction::Reboot));
        assert_eq!(PowerAction::parse("shutdown"), Ok(PowerAction::PowerOff));
        assert_eq!(PowerAction::parse("suspend"), Ok(PowerAction::Suspend));
        assert_eq!(PowerAction::parse("logout"), Ok(PowerAction::LogOut));
        assert_eq!(PowerAction::Reboot.method(), Some("Reboot"));
        assert_eq!(PowerAction::PowerOff.method(), Some("PowerOff"));
        assert_eq!(PowerAction::Suspend.method(), Some("Suspend"));
        assert_eq!(PowerAction::LogOut.method(), None);
    }

    #[test]
    fn power_action_errors_are_reported_when_system_bus_is_missing() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("Tokio runtime should start");
        let error = runtime
            .block_on(request_logind_power_action(None, PowerAction::PowerOff))
            .expect_err("missing system bus must not report success");
        assert!(error.contains("system D-Bus is unavailable"));
    }
}
