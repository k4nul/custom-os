use std::env;
use std::fs::OpenOptions;
use std::path::{Path, PathBuf};
use std::process::Command;

use custom_os_config::{QemuAccelerator, QemuConfig};

const LXD_ROOT: &str = "/snap/lxd/current";
const SMOKE_FW_CFG: &str = "name=opt/io.github.k4nul/custom-os/smoke,string=1";

#[derive(Clone, Debug)]
pub struct QemuEnvironment {
    pub binary: PathBuf,
    pub firmware_code: PathBuf,
    pub firmware_vars: PathBuf,
    pub fallback: bool,
}

impl QemuEnvironment {
    pub fn discover(config: &QemuConfig, project_root: &Path) -> Result<Self, String> {
        let configured = find_in_path(&config.binary);
        let lxd_binary = PathBuf::from(LXD_ROOT).join("bin/qemu-system-x86_64");
        let (binary, fallback) = if let Some(binary) = configured {
            (binary, false)
        } else if lxd_binary.is_file() {
            (lxd_binary, true)
        } else {
            return Err(format!(
                "QEMU executable {} is not on PATH and no supported fallback exists",
                config.binary
            ));
        };

        let configured_firmware = config
            .firmware
            .as_ref()
            .map(|path| project_root.join(path))
            .and_then(|code| firmware_pair_from_code(&code));
        let standard = [
            (
                "/usr/share/OVMF/OVMF_CODE.fd",
                "/usr/share/OVMF/OVMF_VARS.fd",
            ),
            (
                "/usr/share/OVMF/OVMF_CODE_4M.fd",
                "/usr/share/OVMF/OVMF_VARS_4M.fd",
            ),
            (
                "/usr/share/edk2/ovmf/OVMF_CODE.fd",
                "/usr/share/edk2/ovmf/OVMF_VARS.fd",
            ),
        ]
        .into_iter()
        .map(|(code, vars)| (PathBuf::from(code), PathBuf::from(vars)))
        .find(|(code, vars)| code.is_file() && vars.is_file());
        let lxd = (
            PathBuf::from(LXD_ROOT).join("share/qemu/OVMF_CODE.4MB.fd"),
            PathBuf::from(LXD_ROOT).join("share/qemu/OVMF_VARS.4MB.fd"),
        );
        let (firmware_code, firmware_vars) = configured_firmware
            .or(standard)
            .or_else(|| (lxd.0.is_file() && lxd.1.is_file()).then_some(lxd))
            .ok_or_else(|| "OVMF CODE and VARS firmware files were not found".to_owned())?;

        Ok(Self {
            binary,
            firmware_code,
            firmware_vars,
            fallback,
        })
    }

    pub fn command(&self, config: &QemuConfig, project_root: &Path, image: &Path) -> Command {
        let accelerator = select_accelerator(config.accelerator);
        let mut command = Command::new(&self.binary);
        command
            .current_dir(project_root)
            .arg("-machine")
            .arg(format!("{},accel={accelerator}", config.machine))
            .arg("-m")
            .arg(config.memory_mib.to_string())
            .arg("-smp")
            .arg(config.cpus.to_string())
            .args(["-boot", "order=c,strict=on"])
            .arg("-drive")
            .arg(format!(
                "if=none,format=raw,file={},id=custom-os-disk",
                image.display()
            ))
            .args(["-device", "ide-hd,drive=custom-os-disk,bootindex=1"])
            .arg("-drive")
            .arg(format!(
                "if=pflash,format=raw,unit=0,readonly=on,file={}",
                self.firmware_code.display()
            ))
            .arg("-drive")
            .arg(format!(
                "if=pflash,format=raw,unit=1,snapshot=on,file={}",
                self.firmware_vars.display()
            ))
            .args([
                "-serial",
                "stdio",
                "-monitor",
                "none",
                "-nic",
                "none",
                "-no-reboot",
            ])
            .args(["-device", "isa-debug-exit,iobase=0xf4,iosize=0x04"]);
        if config.headless {
            command.args(["-display", "none"]);
        }
        for argument in &config.extra_args {
            command.arg(argument);
        }
        if self.fallback {
            command
                .arg("-L")
                .arg(PathBuf::from(LXD_ROOT).join("share/qemu"));
            command.env(
                "LD_LIBRARY_PATH",
                [
                    format!("{LXD_ROOT}/lib"),
                    format!("{LXD_ROOT}/lib/x86_64-linux-gnu"),
                    format!("{LXD_ROOT}/lib/x86_64-linux-gnu/ceph"),
                ]
                .join(":"),
            );
        }
        command
    }

    pub fn smoke_command(&self, config: &QemuConfig, project_root: &Path, image: &Path) -> Command {
        let mut command = self.command(config, project_root, image);
        command.args(["-fw_cfg", SMOKE_FW_CFG]);
        command
    }
}

fn firmware_pair_from_code(code: &Path) -> Option<(PathBuf, PathBuf)> {
    if !code.is_file() {
        return None;
    }
    let name = code.file_name()?.to_str()?;
    let vars_name = name.replace("CODE", "VARS");
    let vars = code.with_file_name(vars_name);
    vars.is_file().then(|| (code.to_path_buf(), vars))
}

fn find_in_path(command: &str) -> Option<PathBuf> {
    if command.contains('/') {
        let path = PathBuf::from(command);
        return path.is_file().then_some(path);
    }
    env::split_paths(&env::var_os("PATH")?).find_map(|directory| {
        let candidate = directory.join(command);
        candidate.is_file().then_some(candidate)
    })
}

fn select_accelerator(configured: QemuAccelerator) -> &'static str {
    match configured {
        QemuAccelerator::Kvm => "kvm",
        QemuAccelerator::Auto if kvm_available() => "kvm",
        QemuAccelerator::Tcg | QemuAccelerator::Auto => "tcg",
    }
}

fn kvm_available() -> bool {
    OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/kvm")
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_tcg_is_stable() {
        assert_eq!(select_accelerator(QemuAccelerator::Tcg), "tcg");
    }

    #[test]
    fn derives_vars_name_from_code_name() {
        let path = Path::new("/tmp/OVMF_CODE.fd");
        let name = path
            .file_name()
            .unwrap()
            .to_string_lossy()
            .replace("CODE", "VARS");
        assert_eq!(name, "OVMF_VARS.fd");
    }

    #[test]
    fn image_is_attached_as_the_explicit_boot_device() {
        let environment = QemuEnvironment {
            binary: PathBuf::from("qemu-system-x86_64"),
            firmware_code: PathBuf::from("/firmware/OVMF_CODE.fd"),
            firmware_vars: PathBuf::from("/firmware/OVMF_VARS.fd"),
            fallback: false,
        };
        let command = environment.command(
            &QemuConfig::default(),
            Path::new("/project"),
            Path::new("/project/custom-os.img"),
        );
        let arguments = command
            .get_args()
            .map(|argument| argument.to_string_lossy().into_owned())
            .collect::<Vec<_>>();

        assert!(
            arguments
                .windows(2)
                .any(|pair| { pair[0] == "-boot" && pair[1] == "order=c,strict=on" })
        );
        assert!(arguments.iter().any(|argument| {
            argument == "if=none,format=raw,file=/project/custom-os.img,id=custom-os-disk"
        }));
        assert!(
            arguments
                .iter()
                .any(|argument| argument == "ide-hd,drive=custom-os-disk,bootindex=1")
        );
        assert!(!arguments.iter().any(|argument| argument == SMOKE_FW_CFG));
    }

    #[test]
    fn smoke_command_adds_runtime_activation_without_changing_the_image() {
        let environment = QemuEnvironment {
            binary: PathBuf::from("qemu-system-x86_64"),
            firmware_code: PathBuf::from("/firmware/OVMF_CODE.fd"),
            firmware_vars: PathBuf::from("/firmware/OVMF_VARS.fd"),
            fallback: false,
        };
        let command = environment.smoke_command(
            &QemuConfig::default(),
            Path::new("/project"),
            Path::new("/project/custom-os.img"),
        );
        let arguments = command
            .get_args()
            .map(|argument| argument.to_string_lossy().into_owned())
            .collect::<Vec<_>>();

        assert!(
            arguments
                .windows(2)
                .any(|pair| pair[0] == "-fw_cfg" && pair[1] == SMOKE_FW_CFG)
        );
        assert!(arguments.iter().any(|argument| {
            argument == "if=none,format=raw,file=/project/custom-os.img,id=custom-os-disk"
        }));
    }
}
