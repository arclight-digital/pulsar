//! WANTED (warn-only), NOT required -- on both counts deliberately.
//!
//! greenboot-default-health-checks does NOT ship a default-route check, despite
//! being the obvious place for one. What it ships is 01_repository_dns_check.sh,
//! which keys off /etc/ostree/remotes.d -- a directory that is present but
//! EMPTY on a bootc system, because bootc pulls from a container registry and
//! never writes an ostree remote. The script's own "directory is empty,
//! skipping check" branch therefore fires on every boot and it exits 0 without
//! testing networking at all. This file fills that gap honestly.
//!
//! Warn-only because this is a laptop image. Booting with no network is a
//! completely normal state -- no wifi in range, ethernet unplugged, on a
//! plane -- and a REQUIRED network check would roll back a perfectly healthy
//! deployment for it, repeatedly, with no way to stop it from the air.
//!
//! WAITS FOR NETWORKMANAGER TO FINISH STARTING, NOT FOR A ROUTE. greenboot runs
//! about eight seconds into boot and, with NetworkManager-wait-online disabled,
//! nothing holds it for Wi-Fi: a single look failed on every boot on cherenkov
//! (check at 11:18:33, link up at 11:18:36), and a warning that fires on every
//! healthy boot teaches everyone to ignore it.
//!
//! But this check is NOT off the boot path. greenboot-healthcheck.service is
//! wanted by multi-user.target, so the target waits for it, and scx.service is
//! ordered after multi-user.target -- a long wait here delays the scheduler.
//! An earlier version polled for a route for up to a minute, which an offline
//! laptop paid in full on every boot. `nm-online -s` returns as soon as
//! NetworkManager reports startup complete: right after the link comes up when
//! there is one, and almost at once when there is nothing to connect to. The
//! 10s cap bounds the rare slow case.
//!
//! Installed as /usr/lib/greenboot/check/wanted.d/30-network.
//!
//! (Port of system_files/usr/lib/greenboot/check/wanted.d/30-network.sh; the
//! same commands, arguments, output lines and exit codes.)

use pulsar_greenboot::{capture, run, say};

fn main() {
    // `command -v nm-online && nm-online ... || true`: no nm-online, no
    // wait and nothing said; its status never matters
    let _ = std::process::Command::new("nm-online").args(["-s", "-q", "-t", "10"]).status();

    // IPv4 or IPv6: an IPv6-only network is a network
    let v4 = capture("ip", &["route", "show", "default"]).0;
    let v6 = capture("ip", &["-6", "route", "show", "default"]).0;
    if !v4.is_empty() || !v6.is_empty() {
        say("default route present:");
        run("ip", &["route", "show", "default"], true);
        run("ip", &["-6", "route", "show", "default"], true);
        std::process::exit(0);
    }

    say("no default route once NetworkManager finished starting -- system booted without usable networking");
    std::process::exit(1);
}
