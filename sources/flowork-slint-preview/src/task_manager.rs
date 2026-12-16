use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CpuTimes {
    pub name: String,
    pub total: u64,
    pub idle: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CpuUsage {
    pub name: String,
    pub percent: f32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryUsage {
    pub total_bytes: u64,
    pub available_bytes: u64,
    pub swap_total_bytes: u64,
    pub swap_free_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiskIo {
    pub name: String,
    pub read_bytes: u64,
    pub written_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetworkIo {
    pub name: String,
    pub received_bytes: u64,
    pub transmitted_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HardwareTemperature {
    pub label: String,
    pub milli_celsius: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProcessInfo {
    pub pid: u32,
    pub name: String,
    pub state: char,
    pub cpu_ticks: u64,
    pub start_time_ticks: u64,
    pub resident_memory_bytes: u64,
    pub cpu_percent: Option<f32>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SystemMetricsSnapshot {
    pub cpu_usage: Vec<CpuUsage>,
    pub memory_usage: Option<MemoryUsage>,
    pub disk_io: Vec<DiskIo>,
    pub network_io: Vec<NetworkIo>,
    pub gpu_busy_percent: Vec<(String, u8)>,
    pub temperatures: Vec<HardwareTemperature>,
    pub processes: Vec<ProcessInfo>,
}

#[derive(Debug)]
pub struct TaskManagerSampler {
    proc_root: PathBuf,
    drm_class_root: PathBuf,
    hwmon_root: PathBuf,
    page_size: u64,
    logical_cpu_count: usize,
    previous_cpu_times: Option<Vec<CpuTimes>>,
    previous_processes: HashMap<u32, ProcessInfo>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcessSort {
    Pid,
    Name,
    Cpu,
    Memory,
}

impl TaskManagerSampler {
    pub fn new(
        proc_root: impl Into<PathBuf>,
        drm_class_root: impl Into<PathBuf>,
        hwmon_root: impl Into<PathBuf>,
        page_size: u64,
        logical_cpu_count: usize,
    ) -> io::Result<Self> {
        if page_size == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "page size must be greater than zero",
            ));
        }
        if logical_cpu_count == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "logical CPU count must be greater than zero",
            ));
        }

        Ok(Self {
            proc_root: proc_root.into(),
            drm_class_root: drm_class_root.into(),
            hwmon_root: hwmon_root.into(),
            page_size,
            logical_cpu_count,
            previous_cpu_times: None,
            previous_processes: HashMap::new(),
        })
    }

    pub fn sample(&mut self) -> io::Result<SystemMetricsSnapshot> {
        let cpu_times = read_cpu_times(&self.proc_root)?;
        let cpu_usage = self
            .previous_cpu_times
            .as_ref()
            .map(|previous| calculate_cpu_usage(previous, &cpu_times))
            .unwrap_or_default();
        let total_cpu_delta = self
            .previous_cpu_times
            .as_ref()
            .and_then(|previous| cpu_delta(previous, &cpu_times));

        let memory_usage = read_memory_usage(&self.proc_root)?;
        let disk_io = read_disk_io(&self.proc_root)?;
        let network_io = read_network_io(&self.proc_root)?;
        let gpu_busy_percent = read_optional_metrics(&self.drm_class_root, read_gpu_busy_percent)?;
        let temperatures = read_optional_metrics(&self.hwmon_root, read_hwmon_temperatures)?;
        let mut processes = read_processes(&self.proc_root, self.page_size)?;

        for process in &mut processes {
            process.cpu_percent = total_cpu_delta.and_then(|total_delta| {
                self.previous_processes
                    .get(&process.pid)
                    .and_then(|previous| {
                        calculate_process_cpu_percent(
                            previous,
                            process,
                            total_delta,
                            self.logical_cpu_count,
                        )
                    })
            });
        }

        self.previous_cpu_times = Some(cpu_times);
        self.previous_processes = processes
            .iter()
            .cloned()
            .map(|process| (process.pid, process))
            .collect();

        Ok(SystemMetricsSnapshot {
            cpu_usage,
            memory_usage,
            disk_io,
            network_io,
            gpu_busy_percent,
            temperatures,
            processes,
        })
    }
}

fn cpu_delta(previous: &[CpuTimes], current: &[CpuTimes]) -> Option<u64> {
    let previous_total = previous.iter().find(|sample| sample.name == "cpu")?;
    let current_total = current.iter().find(|sample| sample.name == "cpu")?;
    current_total.total.checked_sub(previous_total.total)
}

fn read_optional_metrics<T>(path: &Path, read: fn(&Path) -> io::Result<T>) -> io::Result<T>
where
    T: Default,
{
    match read(path) {
        Ok(metrics) => Ok(metrics),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(T::default()),
        Err(error) => Err(error),
    }
}

pub fn terminate_process(pid: u32) -> io::Result<()> {
    signal_process(pid, "-TERM")
}

pub fn force_kill_process(pid: u32) -> io::Result<()> {
    signal_process(pid, "-KILL")
}

fn signal_process(pid: u32, signal: &str) -> io::Result<()> {
    signal_process_with(Path::new("kill"), pid, signal)
}

fn signal_process_with(program: &Path, pid: u32, signal: &str) -> io::Result<()> {
    if pid <= 1 || pid == std::process::id() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "refusing to signal PID 1 or the current process",
        ));
    }
    if signal != "-TERM" && signal != "-KILL" {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "unsupported process signal",
        ));
    }

    let result = Command::new(program)
        .args([signal, "--", &pid.to_string()])
        .output()?;
    if result.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&result.stderr).trim().to_string();
        Err(io::Error::other(if stderr.is_empty() {
            format!("kill command exited with {}", result.status)
        } else {
            stderr
        }))
    }
}

pub fn parse_cpu_times(raw: &str) -> Vec<CpuTimes> {
    raw.lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let name = fields.next()?;
            if name != "cpu" && !name.strip_prefix("cpu")?.parse::<u32>().is_ok() {
                return None;
            }
            let values = fields
                .map(str::parse::<u64>)
                .collect::<Result<Vec<_>, _>>()
                .ok()?;
            if values.len() < 4 {
                return None;
            }
            let total = values
                .iter()
                .take(8)
                .try_fold(0_u64, |sum, value| sum.checked_add(*value))?;
            let idle = values[3].checked_add(*values.get(4).unwrap_or(&0))?;
            Some(CpuTimes {
                name: name.into(),
                total,
                idle,
            })
        })
        .collect()
}

pub fn calculate_cpu_usage(previous: &[CpuTimes], current: &[CpuTimes]) -> Vec<CpuUsage> {
    current
        .iter()
        .filter_map(|now| {
            let before = previous.iter().find(|sample| sample.name == now.name)?;
            let total_delta = now.total.checked_sub(before.total)?;
            let idle_delta = now.idle.checked_sub(before.idle)?;
            if total_delta == 0 || idle_delta > total_delta {
                return None;
            }
            let busy_delta = total_delta - idle_delta;
            Some(CpuUsage {
                name: now.name.clone(),
                percent: (busy_delta as f64 * 100.0 / total_delta as f64) as f32,
            })
        })
        .collect()
}

pub fn parse_memory_usage(raw: &str) -> Option<MemoryUsage> {
    let mut values = std::collections::HashMap::new();
    for line in raw.lines() {
        let (key, value) = line.split_once(':')?;
        let value = value.split_whitespace().next()?.parse::<u64>().ok()?;
        values.insert(key, value);
    }

    let to_bytes = |key: &str| values.get(key)?.checked_mul(1024);
    let total_bytes = to_bytes("MemTotal")?;
    let available_bytes = to_bytes("MemAvailable")?.min(total_bytes);
    let swap_total_bytes = to_bytes("SwapTotal")?;
    let swap_free_bytes = to_bytes("SwapFree")?.min(swap_total_bytes);
    Some(MemoryUsage {
        total_bytes,
        available_bytes,
        swap_total_bytes,
        swap_free_bytes,
    })
}

pub fn parse_disk_io(raw: &str) -> Vec<DiskIo> {
    raw.lines()
        .filter_map(|line| {
            let fields = line.split_whitespace().collect::<Vec<_>>();
            if fields.len() < 14 {
                return None;
            }
            let sectors_read = fields[5].parse::<u64>().ok()?;
            let sectors_written = fields[9].parse::<u64>().ok()?;
            Some(DiskIo {
                name: fields[2].into(),
                read_bytes: sectors_read.checked_mul(512)?,
                written_bytes: sectors_written.checked_mul(512)?,
            })
        })
        .collect()
}

pub fn parse_network_io(raw: &str) -> Vec<NetworkIo> {
    raw.lines()
        .skip_while(|line| !line.contains(':'))
        .filter_map(|line| {
            let (name, counters) = line.split_once(':')?;
            let fields = counters.split_whitespace().collect::<Vec<_>>();
            if fields.len() < 9 {
                return None;
            }
            Some(NetworkIo {
                name: name.trim().into(),
                received_bytes: fields[0].parse().ok()?,
                transmitted_bytes: fields[8].parse().ok()?,
            })
        })
        .collect()
}

pub fn parse_gpu_busy_percent(raw: &str) -> Option<u8> {
    let value = raw.trim().parse::<u8>().ok()?;
    (value <= 100).then_some(value)
}

pub fn read_cpu_times(proc_root: &Path) -> io::Result<Vec<CpuTimes>> {
    let raw = fs::read_to_string(proc_root.join("stat"))?;
    Ok(parse_cpu_times(&raw))
}

pub fn read_memory_usage(proc_root: &Path) -> io::Result<Option<MemoryUsage>> {
    let raw = fs::read_to_string(proc_root.join("meminfo"))?;
    Ok(parse_memory_usage(&raw))
}

pub fn read_disk_io(proc_root: &Path) -> io::Result<Vec<DiskIo>> {
    let raw = fs::read_to_string(proc_root.join("diskstats"))?;
    Ok(parse_disk_io(&raw))
}

pub fn read_network_io(proc_root: &Path) -> io::Result<Vec<NetworkIo>> {
    let raw = fs::read_to_string(proc_root.join("net/dev"))?;
    Ok(parse_network_io(&raw))
}

pub fn read_gpu_busy_percent(drm_class_root: &Path) -> io::Result<Vec<(String, u8)>> {
    let mut readings = Vec::new();
    for entry in fs::read_dir(drm_class_root)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name
            .strip_prefix("card")
            .is_some_and(|number| !number.is_empty() && number.chars().all(|c| c.is_ascii_digit()))
        {
            continue;
        }
        let metric = entry.path().join("device/gpu_busy_percent");
        let raw = match fs::read_to_string(metric) {
            Ok(raw) => raw,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        let percent = parse_gpu_busy_percent(&raw).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidData, "invalid GPU busy percentage")
        })?;
        readings.push((name, percent));
    }
    readings.sort_by(|left, right| left.0.cmp(&right.0));
    Ok(readings)
}

pub fn read_hwmon_temperatures(root: &Path) -> io::Result<Vec<HardwareTemperature>> {
    let mut readings = Vec::new();
    for device in fs::read_dir(root)? {
        let device = device?;
        let device_path = device.path();
        if !fs::metadata(&device_path)?.is_dir() {
            continue;
        }
        let device_name = match fs::read_to_string(device_path.join("name")) {
            Ok(name) => name.trim().to_string(),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                device.file_name().to_string_lossy().into_owned()
            }
            Err(error) => return Err(error),
        };
        for entry in fs::read_dir(&device_path)? {
            let entry = entry?;
            let filename = entry.file_name().to_string_lossy().into_owned();
            let Some(sensor) = filename
                .strip_prefix("temp")
                .and_then(|name| name.strip_suffix("_input"))
            else {
                continue;
            };
            if !sensor.chars().all(|character| character.is_ascii_digit()) {
                continue;
            }
            let value = match fs::read_to_string(entry.path()) {
                Ok(value) => value,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error),
            };
            let milli_celsius = value.trim().parse::<i64>().map_err(|error| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("invalid hwmon temperature: {error}"),
                )
            })?;
            let label = match fs::read_to_string(device_path.join(format!("temp{sensor}_label"))) {
                Ok(label) if !label.trim().is_empty() => label.trim().to_string(),
                Ok(_) => format!("{device_name} temp{sensor}"),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    format!("{device_name} temp{sensor}")
                }
                Err(error) => return Err(error),
            };
            readings.push(HardwareTemperature {
                label,
                milli_celsius,
            });
        }
    }
    readings.sort_by(|left, right| left.label.cmp(&right.label));
    Ok(readings)
}

pub fn parse_process_stat(raw: &str, page_size: u64) -> Option<ProcessInfo> {
    let open = raw.find('(')?;
    let close = raw.rfind(')')?;
    if close <= open {
        return None;
    }
    let pid = raw[..open].trim().parse::<u32>().ok()?;
    let name = raw[open + 1..close].to_string();
    let fields = raw[close + 1..].split_whitespace().collect::<Vec<_>>();
    if fields.len() <= 21 || page_size == 0 {
        return None;
    }
    let state = fields[0].chars().next()?;
    let user_ticks = fields[11].parse::<u64>().ok()?;
    let system_ticks = fields[12].parse::<u64>().ok()?;
    let start_time_ticks = fields[19].parse::<u64>().ok()?;
    let resident_pages = fields[21].parse::<u64>().ok()?;
    Some(ProcessInfo {
        pid,
        name,
        state,
        cpu_ticks: user_ticks.checked_add(system_ticks)?,
        start_time_ticks,
        resident_memory_bytes: resident_pages.checked_mul(page_size)?,
        cpu_percent: None,
    })
}

pub fn calculate_process_cpu_percent(
    previous: &ProcessInfo,
    current: &ProcessInfo,
    total_cpu_ticks_delta: u64,
    logical_cpu_count: usize,
) -> Option<f32> {
    if previous.pid != current.pid
        || previous.start_time_ticks != current.start_time_ticks
        || total_cpu_ticks_delta == 0
        || logical_cpu_count == 0
    {
        return None;
    }
    let process_delta = current.cpu_ticks.checked_sub(previous.cpu_ticks)?;
    Some(
        (process_delta as f64 * logical_cpu_count as f64 * 100.0 / total_cpu_ticks_delta as f64)
            as f32,
    )
}

pub fn filter_and_sort_processes(
    processes: &[ProcessInfo],
    query: &str,
    sort_by: ProcessSort,
    descending: bool,
) -> Vec<ProcessInfo> {
    let query = query.trim().to_lowercase();
    let mut result = processes
        .iter()
        .filter(|process| {
            query.is_empty()
                || process.name.to_lowercase().contains(&query)
                || process.pid.to_string().contains(&query)
        })
        .cloned()
        .collect::<Vec<_>>();
    result.sort_by(|left, right| {
        let order = match sort_by {
            ProcessSort::Pid => left.pid.cmp(&right.pid),
            ProcessSort::Name => left.name.to_lowercase().cmp(&right.name.to_lowercase()),
            ProcessSort::Cpu => left
                .cpu_percent
                .unwrap_or(0.0)
                .total_cmp(&right.cpu_percent.unwrap_or(0.0)),
            ProcessSort::Memory => left.resident_memory_bytes.cmp(&right.resident_memory_bytes),
        };
        let order = if descending { order.reverse() } else { order };
        order.then_with(|| left.pid.cmp(&right.pid))
    });
    result
}

pub fn read_processes(proc_root: &Path, page_size: u64) -> io::Result<Vec<ProcessInfo>> {
    let mut processes = Vec::new();
    for entry in fs::read_dir(proc_root)? {
        let entry = entry?;
        let filename = entry.file_name();
        if !filename
            .to_string_lossy()
            .chars()
            .all(|character| character.is_ascii_digit())
        {
            continue;
        }
        let pid = match filename.to_string_lossy().parse::<u32>() {
            Ok(pid) => pid,
            Err(_) => continue,
        };
        let stat = match fs::read_to_string(entry.path().join("stat")) {
            Ok(stat) => stat,
            Err(_) => continue,
        };
        if let Some(process) =
            parse_process_stat(&stat, page_size).filter(|process| process.pid == pid)
        {
            processes.push(process);
        }
    }
    processes.sort_by_key(|process| process.pid);
    Ok(processes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn parses_aggregate_and_per_core_cpu_counters() {
        let parsed = parse_cpu_times(
            "cpu  100 20 30 400 5 6 7 8 99 100\ncpu0 50 10 15 200 2 3 4 4 9 10\nintr 1 2 3\n",
        );
        assert_eq!(parsed.len(), 2);
        assert_eq!(
            parsed[0],
            CpuTimes {
                name: "cpu".into(),
                total: 576,
                idle: 405
            }
        );
        assert_eq!(parsed[1].name, "cpu0");
    }

    #[test]
    fn calculates_total_and_per_core_cpu_usage_from_counter_deltas() {
        let before = parse_cpu_times("cpu 10 0 10 80\ncpu0 10 0 10 80\n");
        let after = parse_cpu_times("cpu 20 0 20 160\ncpu0 20 0 20 160\n");
        let usage = calculate_cpu_usage(&before, &after);
        assert_eq!(usage.len(), 2);
        assert_eq!(usage[0].percent, 20.0);
    }

    #[test]
    fn parses_ram_and_swap_using_available_memory_and_kib_units() {
        let memory = parse_memory_usage(
            "MemTotal: 1000 kB\nMemAvailable: 250 kB\nSwapTotal: 500 kB\nSwapFree: 125 kB\n",
        )
        .expect("valid meminfo");
        assert_eq!(memory.total_bytes, 1_024_000);
        assert_eq!(memory.available_bytes, 256_000);
        assert_eq!(memory.swap_total_bytes, 512_000);
        assert_eq!(memory.swap_free_bytes, 128_000);
    }

    #[test]
    fn parses_disk_read_and_write_bytes_from_sector_counters() {
        let disks = parse_disk_io("   8       0 sda 100 0 200 10 300 0 400 20 0 30 40\n");
        assert_eq!(disks.len(), 1);
        assert_eq!(disks[0].name, "sda");
        assert_eq!(disks[0].read_bytes, 102_400);
        assert_eq!(disks[0].written_bytes, 204_800);
    }

    #[test]
    fn parses_network_receive_and_transmit_counters() {
        let interfaces = parse_network_io(
            "Inter-| Receive | Transmit\n face |bytes packets errs drop fifo frame compressed multicast|bytes packets errs drop fifo colls carrier compressed\n  lo: 100 1 0 0 0 0 0 0 250 2 0 0 0 0 0 0\n",
        );
        assert_eq!(interfaces.len(), 1);
        assert_eq!(interfaces[0].name, "lo");
        assert_eq!(interfaces[0].received_bytes, 100);
        assert_eq!(interfaces[0].transmitted_bytes, 250);
    }

    #[test]
    fn validates_optional_gpu_utilization_values() {
        assert_eq!(parse_gpu_busy_percent(" 42\n"), Some(42));
        assert_eq!(parse_gpu_busy_percent("100"), Some(100));
        assert_eq!(parse_gpu_busy_percent("101"), None);
        assert_eq!(parse_gpu_busy_percent("unavailable"), None);

        let root = test_directory("drm");
        let card = root.join("card0/device");
        fs::create_dir_all(&card).expect("create DRM fixture");
        fs::write(card.join("gpu_busy_percent"), "42\n").expect("write GPU utilization");
        fs::create_dir_all(root.join("renderD128")).expect("create non-card fixture");
        let readings = read_gpu_busy_percent(&root).expect("read GPU fixture");
        fs::remove_dir_all(&root).expect("remove DRM fixture");
        assert_eq!(readings, vec![("card0".into(), 42)]);
    }

    #[test]
    fn reports_malformed_hwmon_sensor_and_reads_named_temperatures() {
        let root = test_directory("hwmon");
        let device = root.join("hwmon0");
        fs::create_dir_all(&device).expect("create hwmon fixture");
        fs::write(device.join("name"), "coretemp\n").expect("write device name");
        fs::write(device.join("temp1_input"), "42500\n").expect("write temperature");
        fs::write(device.join("temp1_label"), "Package id 0\n").expect("write sensor label");
        fs::write(device.join("temp2_input"), "broken\n").expect("write invalid temperature");
        assert_eq!(
            read_hwmon_temperatures(&root)
                .expect_err("malformed sensor data must be reported")
                .kind(),
            io::ErrorKind::InvalidData
        );
        fs::remove_file(device.join("temp2_input")).expect("remove invalid sensor");
        let readings = read_hwmon_temperatures(&root).expect("read hwmon fixture");
        fs::remove_dir_all(&root).expect("remove hwmon fixture");
        assert_eq!(
            readings,
            vec![HardwareTemperature {
                label: "Package id 0".into(),
                milli_celsius: 42_500
            }]
        );
    }

    #[test]
    fn parses_process_stat_with_parentheses_in_command_name() {
        let stat =
            "123 (worker (pool)) S 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23";
        let process = parse_process_stat(stat, 4096).expect("valid process stat");
        assert_eq!(process.pid, 123);
        assert_eq!(process.name, "worker (pool)");
        assert_eq!(process.state, 'S');
        assert_eq!(process.cpu_ticks, 23);
        assert_eq!(process.start_time_ticks, 19);
        assert_eq!(process.resident_memory_bytes, 21 * 4096);
    }

    #[test]
    fn calculates_process_cpu_percentage_and_rejects_counter_resets() {
        let before = process(10, "worker", 100, 0.0, 0);
        let after = process(10, "worker", 130, 0.0, 0);
        assert_eq!(
            calculate_process_cpu_percent(&before, &after, 100, 4),
            Some(120.0)
        );
        assert_eq!(calculate_process_cpu_percent(&after, &before, 100, 4), None);
    }

    #[test]
    fn task_sampler_returns_all_metric_sources_and_skips_first_cpu_delta() {
        let fixture = SamplerFixture::new();
        let first = fixture.sampler().sample().expect("first sample");

        assert!(first.cpu_usage.is_empty());
        assert_eq!(first.memory_usage.as_ref().unwrap().total_bytes, 1_024_000);
        assert_eq!(first.disk_io[0].read_bytes, 153_600);
        assert_eq!(first.network_io[0].transmitted_bytes, 400);
        assert_eq!(first.gpu_busy_percent, vec![("card0".into(), 42)]);
        assert_eq!(first.temperatures[0].milli_celsius, 42_500);
        assert_eq!(first.processes[0].pid, 42);
        assert_eq!(first.processes[0].state, 'S');
        assert_eq!(first.processes[0].resident_memory_bytes, 4 * 4096);
        assert_eq!(first.processes[0].cpu_percent, None);
    }

    #[test]
    fn task_sampler_calculates_aggregate_and_per_core_cpu_percent() {
        let fixture = SamplerFixture::new();
        let mut sampler = fixture.sampler();
        sampler.sample().expect("baseline sample");
        fixture.write_snapshot(120, 180, 15, 10, 2, 400, 500);

        let next = sampler.sample().expect("subsequent sample");
        assert_eq!(next.cpu_usage.len(), 2);
        assert_eq!(next.cpu_usage[0].name, "cpu");
        assert_eq!(next.cpu_usage[0].percent, 20.0);
        assert_eq!(next.cpu_usage[1].name, "cpu0");
        assert_eq!(next.processes[0].cpu_percent, Some(10.0));
    }

    #[test]
    fn task_sampler_reports_process_cpu_as_unknown_after_counter_reset() {
        let fixture = SamplerFixture::new();
        let mut sampler = fixture.sampler();
        sampler.sample().expect("baseline sample");
        fixture.write_snapshot(90, 110, 9, 10, 2, 400, 500);

        let next = sampler.sample().expect("sample after reset");
        assert!(next.cpu_usage.is_empty());
        assert_eq!(next.processes[0].cpu_percent, None);
    }

    #[test]
    fn task_sampler_handles_pid_reuse_without_assigning_old_cpu_delta() {
        let fixture = SamplerFixture::new();
        let mut sampler = fixture.sampler();
        sampler.sample().expect("baseline sample");
        fixture.write_snapshot(120, 180, 15, 10, 3, 400, 500);

        let next = sampler.sample().expect("sample after PID reuse");
        assert_eq!(next.processes[0].cpu_percent, None);
    }

    #[test]
    fn task_sampler_does_not_keep_processes_that_disappeared() {
        let fixture = SamplerFixture::new();
        let mut sampler = fixture.sampler();
        sampler.sample().expect("baseline sample");
        fs::remove_dir_all(fixture.proc_root.join("42")).expect("remove process fixture");

        let next = sampler.sample().expect("sample after process exit");
        assert!(next.processes.is_empty());
    }

    #[test]
    fn task_sampler_keeps_optional_gpu_and_temperature_sources_optional() {
        let fixture = SamplerFixture::new_without_optional_devices();
        let sample = fixture.sampler().sample().expect("sample without devices");
        assert!(sample.gpu_busy_percent.is_empty());
        assert!(sample.temperatures.is_empty());
    }

    #[test]
    fn task_sampler_propagates_missing_required_proc_metrics() {
        let fixture = SamplerFixture::new();
        fs::remove_file(fixture.proc_root.join("stat")).expect("remove required proc stat");
        assert_eq!(
            fixture.sampler().sample().unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
    }

    #[test]
    fn task_sampler_exposes_unparseable_memory_as_unavailable() {
        let fixture = SamplerFixture::new();
        fs::write(fixture.proc_root.join("meminfo"), "malformed memory data\n")
            .expect("write malformed memory data");
        let sample = fixture.sampler().sample().expect("sample other metrics");
        assert_eq!(sample.memory_usage, None);
    }

    #[test]
    fn task_sampler_rejects_zero_page_size() {
        let fixture = SamplerFixture::new();
        let error = TaskManagerSampler::new(
            &fixture.proc_root,
            &fixture.drm_root,
            &fixture.hwmon_root,
            0,
            2,
        )
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    }

    #[test]
    fn task_sampler_rejects_zero_logical_cpu_count() {
        let fixture = SamplerFixture::new();
        let error = TaskManagerSampler::new(
            &fixture.proc_root,
            &fixture.drm_root,
            &fixture.hwmon_root,
            4096,
            0,
        )
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    }

    #[test]
    fn task_sampler_rejects_invalid_gpu_readings_instead_of_silently_dropping_them() {
        let fixture = SamplerFixture::new();
        fs::write(
            fixture.drm_root.join("card0/device/gpu_busy_percent"),
            "101\n",
        )
        .expect("write invalid GPU metric");
        assert_eq!(
            fixture.sampler().sample().unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }

    #[test]
    fn task_sampler_rejects_malformed_temperature_readings() {
        let fixture = SamplerFixture::new();
        fs::write(fixture.hwmon_root.join("hwmon0/temp1_input"), "hot\n")
            .expect("write malformed temperature");
        assert_eq!(
            fixture.sampler().sample().unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }

    #[test]
    fn process_cpu_calculation_rejects_reused_pid_with_different_start_time() {
        let before = process(10, "worker", 100, 0.0, 0);
        let mut reused = process(10, "worker", 130, 0.0, 0);
        reused.start_time_ticks += 1;
        assert_eq!(
            calculate_process_cpu_percent(&before, &reused, 100, 4),
            None
        );
    }

    #[test]
    fn process_cpu_calculation_rejects_zero_cpu_delta() {
        let before = process(10, "worker", 100, 0.0, 0);
        assert_eq!(calculate_process_cpu_percent(&before, &before, 0, 4), None);
    }

    #[test]
    fn process_cpu_calculation_survives_process_name_changes() {
        let before = process(10, "worker", 100, 0.0, 0);
        let after = process(10, "replacement", 130, 0.0, 0);
        assert_eq!(
            calculate_process_cpu_percent(&before, &after, 100, 4),
            Some(120.0)
        );
    }

    #[test]
    fn terminate_process_rejects_init_and_current_process() {
        assert_eq!(
            terminate_process(1).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(
            terminate_process(std::process::id()).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
    }

    #[test]
    fn force_kill_process_rejects_pid_zero() {
        assert_eq!(
            force_kill_process(0).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
    }

    #[test]
    fn process_signal_uses_direct_argv_for_target_pid_and_signal() {
        let root = test_directory("signal-argv");
        fs::create_dir_all(&root).expect("create command fixture");
        let capture = root.join("args.txt");
        let program = root.join("kill");
        fs::write(
            &program,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"{}\"\n",
                capture.display()
            ),
        )
        .expect("write fake kill command");
        fs::set_permissions(&program, fs::Permissions::from_mode(0o700))
            .expect("make fake kill executable");

        signal_process_with(&program, 321, "-TERM").expect("signal mock process");
        assert_eq!(
            fs::read_to_string(&capture).expect("read captured args"),
            "-TERM\n--\n321\n"
        );
        signal_process_with(&program, 654, "-KILL").expect("force-kill mock process");
        assert_eq!(
            fs::read_to_string(&capture).expect("read captured args"),
            "-KILL\n--\n654\n"
        );
        fs::remove_dir_all(root).expect("remove command fixture");
    }

    #[test]
    fn process_signal_reports_failed_command_exit_status() {
        let root = test_directory("signal-failure");
        fs::create_dir_all(&root).expect("create command fixture");
        let program = root.join("kill");
        fs::write(&program, "#!/bin/sh\nexit 7\n").expect("write failing kill command");
        fs::set_permissions(&program, fs::Permissions::from_mode(0o700))
            .expect("make fake kill executable");

        let error = signal_process_with(&program, 321, "-TERM").unwrap_err();
        assert!(error.to_string().contains("exit status: 7"));
        fs::remove_dir_all(root).expect("remove command fixture");
    }

    #[test]
    fn process_signal_reports_missing_command() {
        assert_eq!(
            signal_process_with(Path::new("/missing/kill"), 321, "-TERM")
                .unwrap_err()
                .kind(),
            io::ErrorKind::NotFound
        );
    }

    #[test]
    fn process_signal_rejects_unknown_signals_before_spawning() {
        assert_eq!(
            signal_process_with(Path::new("/missing/kill"), 321, "-HUP")
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
    }

    #[test]
    fn filters_processes_and_sorts_deterministically_by_supported_fields() {
        let processes = [
            process(3, "Browser", 0, 3.0, 300),
            process(1, "shell", 0, 0.0, 100),
            process(2, "browser-helper", 0, 2.0, 200),
        ];
        let filtered = filter_and_sort_processes(&processes, "BROWSER", ProcessSort::Memory, true);
        assert_eq!(
            filtered
                .iter()
                .map(|process| process.pid)
                .collect::<Vec<_>>(),
            vec![3, 2]
        );
        assert_eq!(
            filter_and_sort_processes(&processes, "", ProcessSort::Pid, false)
                .iter()
                .map(|process| process.pid)
                .collect::<Vec<_>>(),
            vec![1, 2, 3]
        );
        assert_eq!(
            filter_and_sort_processes(&processes, "", ProcessSort::Name, false)
                .iter()
                .map(|process| process.pid)
                .collect::<Vec<_>>(),
            vec![3, 2, 1]
        );
        assert_eq!(
            filter_and_sort_processes(&processes, "", ProcessSort::Cpu, true)
                .iter()
                .map(|process| process.pid)
                .collect::<Vec<_>>(),
            vec![3, 2, 1]
        );
    }

    fn process(pid: u32, name: &str, cpu_ticks: u64, cpu_percent: f32, memory: u64) -> ProcessInfo {
        ProcessInfo {
            pid,
            name: name.into(),
            state: 'R',
            cpu_ticks,
            start_time_ticks: 1,
            resident_memory_bytes: memory,
            cpu_percent: Some(cpu_percent),
        }
    }

    struct SamplerFixture {
        root: PathBuf,
        proc_root: PathBuf,
        drm_root: PathBuf,
        hwmon_root: PathBuf,
    }

    impl SamplerFixture {
        fn new() -> Self {
            let root = test_directory("sampler");
            let fixture = Self {
                proc_root: root.join("proc"),
                drm_root: root.join("drm"),
                hwmon_root: root.join("hwmon"),
                root,
            };
            fs::create_dir_all(fixture.proc_root.join("net")).expect("create proc fixture");
            fs::create_dir_all(fixture.drm_root.join("card0/device")).expect("create DRM fixture");
            fs::create_dir_all(fixture.hwmon_root.join("hwmon0")).expect("create hwmon fixture");
            fs::write(
                fixture.drm_root.join("card0/device/gpu_busy_percent"),
                "42\n",
            )
            .expect("write GPU fixture");
            fs::write(fixture.hwmon_root.join("hwmon0/name"), "coretemp\n")
                .expect("write hwmon device name");
            fs::write(fixture.hwmon_root.join("hwmon0/temp1_input"), "42500\n")
                .expect("write temperature fixture");
            fs::write(fixture.hwmon_root.join("hwmon0/temp1_label"), "Package\n")
                .expect("write temperature label");
            fixture.write_snapshot(100, 100, 10, 10, 2, 300, 400);
            fixture
        }

        fn new_without_optional_devices() -> Self {
            let fixture = Self::new();
            fs::remove_dir_all(&fixture.drm_root).expect("remove DRM fixture");
            fs::remove_dir_all(&fixture.hwmon_root).expect("remove hwmon fixture");
            fixture
        }

        fn sampler(&self) -> TaskManagerSampler {
            TaskManagerSampler::new(&self.proc_root, &self.drm_root, &self.hwmon_root, 4096, 2)
                .expect("valid sampler configuration")
        }

        fn write_snapshot(
            &self,
            cpu_user: u64,
            cpu_idle: u64,
            process_user: u64,
            process_system: u64,
            start_time: u64,
            disk_sectors: u64,
            network_transmitted: u64,
        ) {
            fs::write(
                self.proc_root.join("stat"),
                format!("cpu {cpu_user} 0 0 {cpu_idle}\ncpu0 {cpu_user} 0 0 {cpu_idle}\n"),
            )
            .expect("write CPU counters");
            fs::write(
                self.proc_root.join("meminfo"),
                "MemTotal: 1000 kB\nMemAvailable: 250 kB\nSwapTotal: 500 kB\nSwapFree: 125 kB\n",
            )
            .expect("write memory counters");
            fs::write(
                self.proc_root.join("diskstats"),
                format!("8 0 sda 100 0 {disk_sectors} 10 300 0 400 20 0 30 40\n"),
            )
            .expect("write disk counters");
            fs::write(
                self.proc_root.join("net/dev"),
                format!("Inter-| Receive | Transmit\n face |bytes packets errs drop fifo frame compressed multicast|bytes packets errs drop fifo colls carrier compressed\nlo: 100 1 0 0 0 0 0 0 {network_transmitted} 2 0 0 0 0 0 0\n"),
            )
            .expect("write network counters");

            let mut fields = vec!["0".to_string(); 22];
            fields[0] = "S".into();
            fields[11] = process_user.to_string();
            fields[12] = process_system.to_string();
            fields[19] = start_time.to_string();
            fields[21] = "4".into();
            fs::create_dir_all(self.proc_root.join("42")).expect("create process fixture");
            fs::write(
                self.proc_root.join("42/stat"),
                format!("42 (worker) {}", fields.join(" ")),
            )
            .expect("write process fixture");
        }
    }

    impl Drop for SamplerFixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    fn test_directory(label: &str) -> PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};

        static NEXT_FIXTURE_ID: AtomicU64 = AtomicU64::new(0);
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock after epoch")
            .as_nanos();
        let sequence = NEXT_FIXTURE_ID.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "flowork-task-manager-{label}-{}-{unique}-{sequence}",
            std::process::id(),
        ))
    }
}
