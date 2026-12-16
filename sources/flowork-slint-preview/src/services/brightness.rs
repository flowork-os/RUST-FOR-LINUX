use std::fs;
use std::io;
use std::path::Path;

const BACKLIGHT_ROOT: &str = "/sys/class/backlight";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrightnessStatus {
    pub device: String,
    pub current: u32,
    pub maximum: u32,
    pub percent: i32,
}

pub fn read_brightness() -> io::Result<Option<BrightnessStatus>> {
    read_brightness_from(Path::new(BACKLIGHT_ROOT))
}

pub fn read_brightness_from(root: &Path) -> io::Result<Option<BrightnessStatus>> {
    let mut devices = fs::read_dir(root)?.collect::<Result<Vec<_>, _>>()?;
    devices.sort_by_key(|entry| entry.file_name());

    let mut invalid_device = None;
    for entry in devices {
        let device = entry.file_name().to_string_lossy().into_owned();
        let directory = entry.path();
        let current = match read_counter(&directory.join("brightness")) {
            Ok(value) => value,
            Err(error) => {
                invalid_device = Some(error);
                continue;
            }
        };
        let maximum = match read_counter(&directory.join("max_brightness")) {
            Ok(value) if value > 0 => value,
            Ok(_) => {
                invalid_device = Some(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("backlight device {device} reports zero maximum brightness"),
                ));
                continue;
            }
            Err(error) => {
                invalid_device = Some(error);
                continue;
            }
        };

        let current = current.min(maximum);
        let percent =
            ((u64::from(current) * 100 + u64::from(maximum) / 2) / u64::from(maximum)) as i32;
        return Ok(Some(BrightnessStatus {
            device,
            current,
            maximum,
            percent,
        }));
    }

    if let Some(error) = invalid_device {
        Err(error)
    } else {
        Ok(None)
    }
}

fn read_counter(path: &Path) -> io::Result<u32> {
    let value = fs::read_to_string(path)?;
    value.trim().parse::<u32>().map_err(|error| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("invalid brightness counter at {}: {error}", path.display()),
        )
    })
}

pub fn brightness_from_percent(percent: u32, maximum: u32) -> io::Result<u32> {
    if percent > 100 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "brightness percentage must be between 0 and 100",
        ));
    }
    if maximum == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "maximum brightness must be greater than zero",
        ));
    }

    let value = (u64::from(maximum) * u64::from(percent) + 50) / 100;
    Ok(value as u32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct BacklightFixture {
        root: PathBuf,
    }

    impl BacklightFixture {
        fn new() -> Self {
            let unique = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("system clock should be after Unix epoch")
                .as_nanos();
            let root = std::env::temp_dir()
                .join(format!("flowork-backlight-{}-{unique}", std::process::id()));
            fs::create_dir_all(&root).expect("create backlight fixture");
            Self { root }
        }

        fn device(&self, name: &str, current: &str, maximum: &str) {
            let device = self.root.join(name);
            fs::create_dir_all(&device).expect("create backlight device");
            fs::write(device.join("brightness"), current).expect("write current brightness");
            fs::write(device.join("max_brightness"), maximum).expect("write maximum brightness");
        }
    }

    impl Drop for BacklightFixture {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.root).expect("remove backlight fixture");
        }
    }

    #[test]
    fn reads_current_and_maximum_brightness_from_fixture_sysfs() {
        let fixture = BacklightFixture::new();
        fixture.device("intel_backlight", "500\n", "1000\n");

        assert_eq!(
            read_brightness_from(&fixture.root).expect("read fixture"),
            Some(BrightnessStatus {
                device: "intel_backlight".into(),
                current: 500,
                maximum: 1000,
                percent: 50,
            })
        );
    }

    #[test]
    fn selects_backlight_devices_deterministically() {
        let fixture = BacklightFixture::new();
        fixture.device("z_backlight", "80", "100");
        fixture.device("a_backlight", "20", "100");

        let status = read_brightness_from(&fixture.root)
            .expect("read fixture")
            .expect("backlight should be present");
        assert_eq!(status.device, "a_backlight");
        assert_eq!(status.percent, 20);
    }

    #[test]
    fn clamps_invalid_current_counter_to_device_maximum() {
        let fixture = BacklightFixture::new();
        fixture.device("panel", "150", "100");

        let status = read_brightness_from(&fixture.root)
            .expect("read fixture")
            .expect("backlight should be present");
        assert_eq!(status.current, 100);
        assert_eq!(status.percent, 100);
    }

    #[test]
    fn reports_no_backlight_without_failing() {
        let fixture = BacklightFixture::new();
        assert_eq!(read_brightness_from(&fixture.root).unwrap(), None);
    }

    #[test]
    fn rejects_zero_maximum_brightness() {
        let fixture = BacklightFixture::new();
        fixture.device("panel", "1", "0");

        assert_eq!(
            read_brightness_from(&fixture.root)
                .expect_err("zero maximum should be invalid")
                .kind(),
            io::ErrorKind::InvalidData
        );
    }

    #[test]
    fn maps_percentage_boundaries_to_device_brightness() {
        assert_eq!(brightness_from_percent(0, 1000).unwrap(), 0);
        assert_eq!(brightness_from_percent(100, 1000).unwrap(), 1000);
        assert_eq!(brightness_from_percent(50, 1001).unwrap(), 501);
    }

    #[test]
    fn rejects_invalid_brightness_percentage_and_maximum() {
        assert_eq!(
            brightness_from_percent(101, 100)
                .expect_err("percentages above the slider range must fail")
                .kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(
            brightness_from_percent(50, 0)
                .expect_err("zero maximum must fail")
                .kind(),
            io::ErrorKind::InvalidInput
        );
    }
}
