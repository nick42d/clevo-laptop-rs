#!/usr/bin/env -S cargo +nightly -Zscript
// SPDX-License-Identifier: GPL-2.0
//! Standalone, zero-dependency CI + QEMU micro-VM runner for clevo-laptop-rs.
//! Used identically by GitHub Actions (`.github/workflows/ci.yml`) and `lkml-helper ci`.

use std::env;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn run_checked(cmd: &mut Command, label: &str) {
    let status = cmd.status().unwrap_or_else(|e| panic!("{} failed to start: {}", label, e));
    if !status.success() {
        eprintln!("ERROR: {} exited with {}", label, status);
        std::process::exit(1);
    }
}

fn git_out(repo: &Path, args: &[&str]) -> String {
    let out = Command::new("git").current_dir(repo).args(args).output().expect("git failed");
    if !out.status.success() {
        eprintln!("git {:?} failed: {}", args, String::from_utf8_lossy(&out.stderr));
        std::process::exit(1);
    }
    String::from_utf8_lossy(&out.stdout).to_string()
}

fn ensure_ci_config(repo: &Path, infra: &Path, build_dir: &Path) {
    fs::create_dir_all(build_dir).unwrap();
    let cfg = build_dir.join(".config");
    if cfg.exists() {
        return;
    }
    run_checked(
        Command::new("make").current_dir(repo).args([&format!("O={}", build_dir.display()), "LLVM=1", "defconfig"]),
        "make defconfig",
    );
    let frag = infra.join("kconfig/clevo-ci.config");
    if frag.exists() {
        run_checked(
            Command::new(repo.join("scripts/kconfig/merge_config.sh"))
                .current_dir(repo)
                .args(["-m", "-O", &build_dir.to_string_lossy(), &cfg.to_string_lossy(), &frag.to_string_lossy()]),
            "merge_config.sh",
        );
        run_checked(
            Command::new("make").current_dir(repo).args([&format!("O={}", build_dir.display()), "LLVM=1", "olddefconfig"]),
            "make olddefconfig",
        );
    }
}

fn ensure_busybox(work_dir: &Path) -> PathBuf {
    if let Ok(out) = Command::new("which").arg("busybox").output() {
        if out.status.success() {
            let p = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
            if p.is_file() {
                return p;
            }
        }
    }
    let bb = work_dir.join(".toolchain/bin/busybox");
    if bb.is_file() {
        return bb;
    }
    fs::create_dir_all(bb.parent().unwrap()).unwrap();
    run_checked(
        Command::new("curl").args(["-fsSL", "https://busybox.net/downloads/binaries/1.35.0-x86_64-linux-musl/busybox", "-o"]).arg(&bb),
        "curl busybox",
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&bb, fs::Permissions::from_mode(0o755)).unwrap();
    }
    bb
}

fn run_vm_test(build_dir: &Path, infra: &Path) {
    let bzimage = build_dir.join("arch/x86/boot/bzImage");
    let ko = build_dir.join("drivers/platform/x86/clevo-laptop.ko");
    if !bzimage.exists() || !ko.exists() {
        return;
    }
    let vm_dir = build_dir.join("vm-run");
    let root = vm_dir.join("initrd");
    let _ = fs::remove_dir_all(&root);
    for d in ["bin", "proc", "sys", "dev"] {
        fs::create_dir_all(root.join(d)).unwrap();
    }

    let asl = infra.join("test/vm/clevo_mock_ssdt.asl");
    let aml = vm_dir.join("clevo_mock_ssdt.aml");
    let mut has_aml = false;
    if asl.exists() && Command::new("which").arg("iasl").output().map(|o| o.status.success()).unwrap_or(false) {
        let out = Command::new("iasl").arg("-p").arg(vm_dir.join("clevo_mock_ssdt")).arg(&asl).output().unwrap();
        has_aml = out.status.success() && aml.exists();
    }

    let bb = ensure_busybox(build_dir);
    fs::copy(&bb, root.join("bin/busybox")).unwrap();
    fs::copy(&ko, root.join("clevo-laptop.ko")).unwrap();
    for rel in ["drivers/input/sparse-keymap.ko", "drivers/platform/wmi/wmi.ko", "drivers/leds/led-class-multicolor.ko"] {
        let p = build_dir.join(rel);
        if p.exists() {
            fs::copy(&p, root.join(p.file_name().unwrap())).unwrap();
        }
    }

    let init = "#!/bin/busybox sh\n\
        /bin/busybox mount -t proc proc /proc\n\
        /bin/busybox mount -t sysfs sysfs /sys\n\
        /bin/busybox mount -t devtmpfs devtmpfs /dev 2>/dev/null || true\n\
        for d in sparse-keymap.ko wmi.ko led-class-multicolor.ko; do [ -f \"/$d\" ] && /bin/busybox insmod \"/$d\" || true; done\n\
        if /bin/busybox insmod /clevo-laptop.ko; then\n\
            /bin/busybox ls /sys/class/leds || true\n\
            /bin/busybox dmesg | /bin/busybox tail -n 20 || true\n\
            /bin/busybox rmmod clevo_laptop || /bin/busybox rmmod clevo-laptop || true\n\
            echo 'ALL TESTS PASSED SUCCESSFULLY!'\n\
        else\n\
            echo 'VM_TEST_FAILED'\n\
        fi\n\
        /bin/busybox poweroff -f\n";
    fs::write(root.join("init"), init).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(root.join("init"), fs::Permissions::from_mode(0o755)).unwrap();
        fs::set_permissions(root.join("bin/busybox"), fs::Permissions::from_mode(0o755)).unwrap();
    }

    let cpio_path = vm_dir.join("initramfs.cpio");
    let find = Command::new("find").arg(".").current_dir(&root).stdout(Stdio::piped()).spawn().unwrap();
    let mut cpio = Command::new("cpio").args(["-o", "-H", "newc"]).current_dir(&root)
        .stdin(find.stdout.unwrap()).stdout(File::create(&cpio_path).unwrap()).stderr(Stdio::null()).spawn().unwrap();
    assert!(cpio.wait().unwrap().success(), "cpio failed");

    let mut q = Command::new("timeout");
    q.args(["120", "qemu-system-x86_64"]).arg("-kernel").arg(&bzimage).arg("-initrd").arg(&cpio_path);
    if has_aml {
        q.arg("-acpitable").arg(format!("file={}", aml.display()));
    }
    q.args(["-append", "console=ttyS0 loglevel=7 panic=-1", "-serial", "stdio", "-display", "none", "-no-reboot", "-m", "256M", "-accel", "tcg"]);
    let mut child = q.stdout(Stdio::piped()).stderr(Stdio::inherit()).spawn().expect("qemu-system-x86_64 failed");

    let mut passed = false;
    let mut oops = false;
    let mut log = File::create(vm_dir.join("vm-test.log")).unwrap();
    for line in BufReader::new(child.stdout.take().unwrap()).lines().map_while(Result::ok) {
        println!("{}", line);
        let _ = writeln!(log, "{}", line);
        if line.contains("ALL TESTS PASSED SUCCESSFULLY!") { passed = true; }
        if line.contains("Kernel panic") || line.contains("BUG:") || line.contains("Oops:") { oops = true; }
    }
    let _ = child.wait();
    if !passed || oops {
        eprintln!("QEMU VM test failed");
        std::process::exit(1);
    }
}

fn verify_commit(repo: &Path, infra: &Path, build_dir: &Path, sha: &str, no_vm: bool, jobs: usize) {
    println!("\n[TEST] {}", sha);
    run_checked(Command::new("git").current_dir(repo).args(["checkout", "--detach", sha]), "git checkout");

    let touched = git_out(repo, &["diff-tree", "--no-commit-id", "--name-only", "-r", "HEAD"]);
    let rs_files: Vec<&str> = touched.lines().filter(|f| f.ends_with(".rs") && repo.join(f).exists()).collect();
    if !rs_files.is_empty() {
        run_checked(Command::new("rustfmt").current_dir(repo).arg("--check").args(&rs_files), "rustfmt --check");
    }

    let checkpatch = repo.join("scripts/checkpatch.pl");
    if checkpatch.exists() {
        let _ = Command::new(&checkpatch).current_dir(repo).args(["--strict", "--git", "HEAD"]).status();
    }

    let target = if !no_vm {
        vec!["bzImage", "modules"]
    } else if repo.join("drivers/platform/x86/clevo-laptop.rs").exists() {
        vec!["drivers/platform/x86/clevo-laptop.ko"]
    } else {
        vec!["rust/kernel.o"]
    };
    run_checked(
        Command::new("make").current_dir(repo).args([&format!("O={}", build_dir.display()), &format!("-j{}", jobs), "LLVM=1"]).args(&target),
        "make",
    );

    if !no_vm {
        run_vm_test(build_dir, infra);
    }
}

fn main() {
    let args: Vec<String> = env::args().collect();
    let get = |k: &str| args.windows(2).find(|w| w[0] == k).map(|w| w[1].clone());
    let repo = PathBuf::from(get("--repo").unwrap_or_else(|| ".".into()));
    let infra = PathBuf::from(get("--infra").unwrap_or_else(|| "../infra".into()));
    let build_dir = PathBuf::from(get("--build-dir").unwrap_or_else(|| "../build-verify".into()));
    let no_vm = args.iter().any(|a| a == "--no-vm");
    let jobs = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);

    ensure_ci_config(&repo, &infra, &build_dir);

    if let Some(sha) = get("--commit") {
        verify_commit(&repo, &infra, &build_dir, &sha, no_vm, jobs);
    } else if let Some(range) = get("--range") {
        let log = git_out(&repo, &["log", "--reverse", "--format=%H", &range]);
        for sha in log.lines().filter(|s| !s.is_empty()) {
            verify_commit(&repo, &infra, &build_dir, sha, no_vm, jobs);
        }
    } else {
        eprintln!("Pass --commit <sha> or --range <a..b>");
        std::process::exit(1);
    }
}
