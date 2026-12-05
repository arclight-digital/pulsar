//! bench-up and ssh: the bench VM on the bench host, from `$BENCH` (default
//! /var/tmp/pulsar-installer-vm; an empty BENCH is the default too).
use crate::fail;
use std::ffi::{OsStr, OsString};
use std::os::unix::process::CommandExt;
use std::process::Command;

/// Replaces this process with PROG; returns only when it could not start.
fn exec(prog: &str, args: &[&OsStr]) -> i32 {
    let e = Command::new(prog).args(args).exec();
    fail(format_args!("{prog}: {e}"))
}

const BENCH: &str = "/var/tmp/pulsar-installer-vm";

fn bench() -> OsString {
    match std::env::var_os("BENCH") {
        Some(b) if !b.is_empty() => b,
        _ => OsString::from(BENCH),
    }
}

/// `bench-up TARGET.qcow2 SERIAL`: boot the bench VM with one target disk.
/// In $BENCH: bench.qcow2 the bench's own disk, bench-vars.fd its firmware
/// variables, seed.iso its cloud-init; TARGET (a path from $BENCH) is the
/// target, its virtio serial SERIAL, so the VM sees
/// /dev/disk/by-id/virtio-SERIAL. Port 2222 on 127.0.0.1 is its ssh; the
/// console goes to bench-serial.log and the pid to bench.pid. qemu replaces
/// this process. A missing argument is an empty one.
pub fn bench_up(args: &[OsString]) -> i32 {
    let dir = bench();
    if let Err(e) = std::env::set_current_dir(&dir) {
        return fail(format_args!("{}: {e}", dir.to_string_lossy()));
    }
    let empty = OsString::new();
    let target = args.first().unwrap_or(&empty);
    let serial = args.get(1).unwrap_or(&empty);
    let mut drive = OsString::from("file=");
    drive.push(target);
    drive.push(",if=none,id=t,format=qcow2");
    let mut device = OsString::from("virtio-blk-pci,drive=t,serial=");
    device.push(serial);
    let argv: Vec<&OsStr> = vec![
        "-name".as_ref(),
        "bench".as_ref(),
        "-machine".as_ref(),
        "q35,accel=kvm".as_ref(),
        "-cpu".as_ref(),
        "host".as_ref(),
        "-smp".as_ref(),
        "4".as_ref(),
        "-m".as_ref(),
        "8192".as_ref(),
        "-drive".as_ref(),
        "if=pflash,format=raw,readonly=on,file=/usr/share/edk2/ovmf/OVMF_CODE.fd".as_ref(),
        "-drive".as_ref(),
        "if=pflash,format=raw,file=bench-vars.fd".as_ref(),
        "-drive".as_ref(),
        "file=bench.qcow2,if=virtio,format=qcow2".as_ref(),
        "-drive".as_ref(),
        drive.as_os_str(),
        "-device".as_ref(),
        device.as_os_str(),
        "-cdrom".as_ref(),
        "seed.iso".as_ref(),
        "-netdev".as_ref(),
        "user,id=n0,hostfwd=tcp:127.0.0.1:2222-:22".as_ref(),
        "-device".as_ref(),
        "virtio-net-pci,netdev=n0".as_ref(),
        "-display".as_ref(),
        "none".as_ref(),
        "-serial".as_ref(),
        "file:bench-serial.log".as_ref(),
        "-pidfile".as_ref(),
        "bench.pid".as_ref(),
    ];
    exec("qemu-system-x86_64", &argv)
}

/// `ssh [ARGS...]`: ssh into the bench VM as `tester`, with $BENCH/id and
/// no agent, known-hosts file or host key check (each bench VM is new);
/// ARGS go to ssh after the host, so they are a command to run there. ssh
/// replaces this process.
pub fn ssh(args: &[OsString]) -> i32 {
    let mut id = bench();
    id.push("/id");
    let mut argv: Vec<&OsStr> = vec![
        "-q".as_ref(),
        "-i".as_ref(),
        id.as_os_str(),
        "-p".as_ref(),
        "2222".as_ref(),
        "-o".as_ref(),
        "IdentitiesOnly=yes".as_ref(),
        "-o".as_ref(),
        "IdentityAgent=none".as_ref(),
        "-o".as_ref(),
        "StrictHostKeyChecking=no".as_ref(),
        "-o".as_ref(),
        "UserKnownHostsFile=/dev/null".as_ref(),
        "-o".as_ref(),
        "ConnectTimeout=5".as_ref(),
        "tester@127.0.0.1".as_ref(),
    ];
    argv.extend(args.iter().map(|a| a.as_os_str()));
    exec("ssh", &argv)
}
