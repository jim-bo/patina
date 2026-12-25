//! Where the networks Patina builds itself (StarDist, Cellpose-SAM, both
//! run with candle) do their arithmetic: the CPU, or a GPU in a build that
//! has one compiled in (`--features cuda` for NVIDIA, `metal` on Apple).
//!
//! Chosen once per process: [`choose`] (the worker's `--device`), else the
//! `PATINA_DEVICE` environment variable (`cpu`, `cuda`, `cuda:1`, `metal`),
//! else the CPU. Networks loaded through tract (ONNX files) always run on
//! the CPU.

use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

use candle_core::Device;

static CHOSEN: OnceLock<Device> = OnceLock::new();

/// Open the device `name` names: `cpu`, `cuda`, `cuda:N`, `metal` or
/// `metal:N`.
pub fn open(name: &str) -> Result<Device, String> {
    let name = name.trim().to_ascii_lowercase();
    let (kind, n) = match name.split_once(':') {
        Some((k, n)) => (
            k.to_owned(),
            n.parse::<usize>()
                .map_err(|_| format!("device {name}: the number after : is not a whole number"))?,
        ),
        None => (name.clone(), 0),
    };
    match kind.as_str() {
        "cpu" => Ok(Device::Cpu),
        "cuda" | "gpu" => Device::new_cuda(n).map_err(|e| {
            format!("device {name}: {e} (a CUDA build is made with --features cuda, on a computer with the CUDA toolkit)")
        }),
        "metal" => Device::new_metal(n).map_err(|e| {
            format!("device {name}: {e} (a Metal build is made with --features metal, on a Mac)")
        }),
        _ => Err(format!("device {name}: use cpu, cuda, cuda:N or metal")),
    }
}

/// Use `name` for every network from now on. Fails if the device cannot be
/// opened, or a device was already in use.
pub fn choose(name: &str) -> Result<(), String> {
    let d = open(name)?;
    let label = describe_device(&d);
    CHOSEN
        .set(d)
        .map_err(|_| format!("the device is already {}; it is chosen once", describe()))?;
    log::info!("networks run on {label}");
    Ok(())
}

/// The device networks run on.
pub fn device() -> Device {
    CHOSEN
        .get_or_init(|| match std::env::var("PATINA_DEVICE") {
            Ok(name) if !name.trim().is_empty() => match open(&name) {
                Ok(d) => {
                    log::info!("networks run on {} (PATINA_DEVICE)", describe_device(&d));
                    d
                }
                Err(e) => {
                    log::error!("PATINA_DEVICE: {e}; networks run on the CPU");
                    Device::Cpu
                }
            },
            _ => Device::Cpu,
        })
        .clone()
}

/// Wait until no other thread is using the GPU, and keep it until the guard
/// is dropped. An NVIDIA GPU sent work by several threads at once gave wrong
/// numbers without an error (issue 544), so a network holds this from its
/// first tensor until its answer is read. On the processor nothing waits.
pub fn turn() -> Option<MutexGuard<'static, ()>> {
    turn_on(&device())
}

fn turn_on(device: &Device) -> Option<MutexGuard<'static, ()>> {
    static TURN: Mutex<()> = Mutex::new(());
    (!device.is_cpu()).then(|| TURN.lock().unwrap_or_else(PoisonError::into_inner))
}

/// `cpu`, `cuda:0` or `metal:0`, for logs and job records.
pub fn describe() -> String {
    describe_device(&device())
}

fn describe_device(d: &Device) -> String {
    match d.location() {
        candle_core::DeviceLocation::Cpu => "cpu".into(),
        candle_core::DeviceLocation::Cuda { gpu_id } => format!("cuda:{gpu_id}"),
        candle_core::DeviceLocation::Metal { gpu_id } => format!("metal:{gpu_id}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_processor_is_shared() {
        let (a, b) = (turn_on(&Device::Cpu), turn_on(&Device::Cpu));
        assert!(a.is_none() && b.is_none());
    }

    #[test]
    fn names_are_checked() {
        assert!(matches!(open("cpu"), Ok(Device::Cpu)));
        assert!(matches!(open(" CPU "), Ok(Device::Cpu)));
        assert!(open("tpu").unwrap_err().contains("use cpu"));
        assert!(open("cuda:x").unwrap_err().contains("whole number"));
        // This build has no CUDA: the error says how to get one.
        #[cfg(not(feature = "cuda"))]
        assert!(open("cuda").unwrap_err().contains("--features cuda"));
    }
}
