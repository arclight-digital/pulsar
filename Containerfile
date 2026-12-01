ARG FEDORA_VERSION=45
# ===========================================================================
# userland: Pulsar's own files, nothing else. One stage, so the image's
# software is one set of files the gate checks and the nightly copies in
# whole (COPY --from=userland below the base marker). Each file's purpose is
# described where the step that uses it runs.
# ===========================================================================
FROM scratch AS userland
COPY scripts/check-scx-btf.sh /usr/libexec/pulsar/check-scx-btf.sh
COPY scripts/gg scripts/ggm /usr/bin/
COPY system_files/ /
COPY cli/pulsar /usr/bin/pulsar
COPY cli/lib/ /usr/lib/pulsar/cli/
COPY scripts/rpm-sbom.sh /usr/libexec/pulsar/rpm-sbom.sh
COPY scripts/flatpak-defaults.sh /usr/libexec/pulsar/flatpak-defaults.sh
COPY scripts/gamemode-group.sh /usr/libexec/pulsar/gamemode-group.sh
COPY scripts/alive-timeout.sh /usr/libexec/pulsar/alive-timeout.sh
COPY scripts/pulsar-agent-gate /usr/libexec/pulsar/pulsar-agent-gate
COPY scripts/pulsar-mcp /usr/libexec/pulsar/pulsar-mcp
COPY scripts/steam-gpu-watch.sh /usr/libexec/pulsar/steam-gpu-watch.sh
COPY docs/releases.md /usr/share/pulsar/releases.md
COPY scripts/pulsar-screen scripts/pulsar-menu scripts/pulsar-shortcuts /usr/libexec/pulsar/
COPY scripts/doc-portal-watch.sh /usr/libexec/pulsar/doc-portal-watch.sh
COPY scripts/pulsar-presence /usr/libexec/pulsar/pulsar-presence
COPY scripts/steam-grants.sh /usr/libexec/pulsar/steam-grants.sh
COPY scripts/pulsar-esp-fallback /usr/libexec/pulsar/pulsar-esp-fallback
COPY scripts/pulsar-theme scripts/pulsar-theme-picker scripts/pulsar_theme_engine.py scripts/pulsar_theme_cards.py scripts/pulsar_whats_new.py scripts/pulsar_gui.py scripts/pulsar-settings scripts/pulsar-agents scripts/pulsar-welcome /usr/libexec/pulsar/

# ===========================================================================
# flatpak-fix: the base's own flatpak, rebuilt with one upstream fix that no
# release has yet. Nothing from this stage ships but the RPMs in /out; the
# build dependencies it installs stay here.
#
# THE BUG. flatpak locks every deployment an app has mounted (a read lock on
# its files/.ref, held by bwrap for the sandbox's life), and an update or
# uninstall keeps a locked deployment in .removed until the app exits. For
# extensions the lock was never taken: flatpak-run.c looked for the .ref at
# files/<mount dir>/.ref, which does not exist, instead of files/.ref. So an
# update to an extension deletes the copy a running app has mounted, at once.
# Upstream: flatpak ee9f87b05638 "run: Fix lock-file path check for
# extensions" (2026-11-26, issues 4866 and 5398), after 1.18.6 and 1.19.4.
#
# What it did here: cherenkov, 2026-12-01. GNOME Software's automatic update
# put in new 26.08 Compat.i386, GL.default and GL32.default at 10:38 under a
# Steam started two days before. Steam's own helpers failed on libdrm.so.2 at
# 10:51, and every game launch died in 3 s, before Proton ran, until Steam was
# restarted. Measured on the running sandbox: its runtime's .ref had two
# locks, its Compat.i386 .ref none. gl-nvidia.sh's masking of the NVIDIA GL
# extensions works around the same bug for those alone.
#
# Verified before it went in: upstream's own regression test ("extensions are
# locked while in use": start an app, uninstall its extension, the files must
# still be there inside the sandbox) fails on Fedora's 1.18.4 build and passes
# on this rebuild of it.
#
# How. The exact build the base has, by NVR, from Koji (which keeps every
# build; the updates repo drops a version once a newer one lands), signed by
# the same key as the installed package and checked with rpm -K against the
# keys the image trusts. The patch goes in as Patch0, which the spec's
# %autosetup -p1 applies at fuzz 0. Release gets .pulsar1, so `rpm -q flatpak`
# says which build is installed. %check is skipped: it needs bwrap and a
# session bus the build has neither of.
#
# DROP THIS STAGE when Fedora's flatpak has the fix. The day it does, the
# patch reverse-applies to its source: this stage then builds nothing, the
# install step below says so in the build log, and the image keeps Fedora's
# flatpak. A patch that applies neither way (the code moved) fails the build,
# because then nobody knows whether the image locks extensions.
# ===========================================================================
FROM quay.io/fedora-ostree-desktops/silverblue:${FEDORA_VERSION} AS flatpak-fix
ARG FEDORA_VERSION
RUN set -eu; \
    mkdir -p /out /w/src; cd /w; \
    V=$(rpm -q --qf '%{VERSION}' flatpak); R=$(rpm -q --qf '%{RELEASE}' flatpak); \
    NVR="flatpak-${V}-${R}"; ENC=$(printf '%s' "${V}" | sed 's/\^/%5E/g'); \
    K=$(rpm -q --qf '%{RSAHEADER:pgpsig}' flatpak | sed -n 's/.*Key ID \([0-9a-f]*\).*/\1/p'); K=${K: -8}; \
    [ -n "${K}" ] || { echo "FATAL: ${NVR} carries no signature key id"; exit 1; }; \
    URL="https://kojipkgs.fedoraproject.org/packages/flatpak/${ENC}/${R}/data/signed/${K}/src/flatpak-${ENC}-${R}.src.rpm"; \
    for attempt in 1 2 3; do \
      curl -fsSL --retry 2 -o src.rpm "${URL}" && break; \
      [ "${attempt}" = 3 ] && { echo "FATAL: could not fetch ${URL}"; exit 1; }; \
      echo "attempt ${attempt} failed (koji ${NVR}.src.rpm); retrying" >&2; sleep $((attempt * 15)); \
    done; \
    FK=/usr/share/pki/rpm-gpg/RPM-GPG-KEY-fedora-${FEDORA_VERSION}-primary; \
    rpm --import "${FK}"; \
    rpm -q gpg-pubkey --qf '%{VERSION}\n' | grep -qi "${K}$" || \
      { echo "FATAL: ${NVR} is signed by ${K}, not by ${FK}"; exit 1; }; \
    rpm -K src.rpm | grep -q ': digests signatures OK$' || \
      { rpm -K src.rpm; echo "FATAL: ${NVR}.src.rpm does not verify against the image's keys"; exit 1; }; \
    for attempt in 1 2 3; do \
      dnf5 install -y patch rpm-build && break; \
      [ "${attempt}" = 3 ] && { echo "FATAL: could not install patch and rpm-build"; exit 1; }; \
      echo "attempt ${attempt} failed (patch, rpm-build); retrying" >&2; sleep $((attempt * 15)); \
    done; \
    cd src; rpm2cpio ../src.rpm | cpio -idm --quiet; \
    printf '%s\n' \
      'diff --git a/common/flatpak-run.c b/common/flatpak-run.c' \
      '--- a/common/flatpak-run.c' \
      '+++ b/common/flatpak-run.c' \
      '@@ -161,7 +161,6 @@ flatpak_run_add_extension_args (FlatpakBwrap      *bwrap,' \
      '       g_autofree char *directory = g_build_filename (target_path, ext->directory, NULL);' \
      '       g_autofree char *full_directory = g_build_filename (directory, ext->subdir_suffix, NULL);' \
      '       g_autofree char *ref_file = g_build_filename (full_directory, ".ref", NULL);' \
      '-      g_autofree char *ref_subpath = g_build_filename (ext->directory, ".ref", NULL);' \
      '       glnx_autofd int ext_files_dfd = -1;' \
      ' ' \
      '       if (ext->needs_tmpfs)' \
      '@@ -183,7 +182,7 @@ flatpak_run_add_extension_args (FlatpakBwrap      *bwrap,' \
      ' ' \
      '       if (glnx_opendirat (AT_FDCWD, ext->files_path, FALSE, &ext_files_dfd, NULL))' \
      '         {' \
      '-          glnx_autofd int ref_fd = glnx_chaseat (ext_files_dfd, ref_subpath,' \
      '+          glnx_autofd int ref_fd = glnx_chaseat (ext_files_dfd, ".ref",' \
      '                                                  GLNX_CHASE_RESOLVE_BENEATH,' \
      '                                                  NULL);' \
      '           if (ref_fd >= 0)' \
      > pulsar-extension-lock.patch; \
    set -- flatpak-*.tar.xz; \
    [ "$#" = 1 ] && [ -f "$1" ] || { echo "FATAL: expected one flatpak-*.tar.xz in ${NVR}.src.rpm, found: $*"; exit 1; }; \
    TB=$1; \
    mkdir t; tar xJf "${TB}" -C t --strip-components=1; \
    if patch -s -F0 -p1 --dry-run -d t < pulsar-extension-lock.patch >/dev/null; then :; \
    elif patch -s -F0 -p1 -R --dry-run -d t < pulsar-extension-lock.patch >/dev/null; then \
      echo "${NVR}" > /out/UPSTREAM-FIXED; \
      echo "${NVR} already has the extension lock fix: drop the flatpak-fix stage"; exit 0; \
    else \
      echo "FATAL: the extension lock fix applies to ${NVR} neither forward nor in reverse;"; \
      echo "       read common/flatpak-run.c flatpak_run_add_extension_args and rebase or drop it"; exit 1; \
    fi; \
    rm -rf t; \
    grep -q '^%autosetup .*-p1' flatpak.spec || { echo "FATAL: flatpak.spec no longer applies patches with %autosetup -p1"; exit 1; }; \
    ! grep -q '^Patch[0-9]*:' flatpak.spec || { echo "FATAL: flatpak.spec carries its own patches now; number ours after them"; exit 1; }; \
    sed -i '/^Source0:/a Patch0:         pulsar-extension-lock.patch' flatpak.spec; \
    [ "$(grep -c '^Patch0:' flatpak.spec)" = 1 ] || { echo "FATAL: Patch0 did not land in flatpak.spec"; exit 1; }; \
    for attempt in 1 2 3; do \
      dnf5 builddep -y flatpak.spec && break; \
      [ "${attempt}" = 3 ] && { echo "FATAL: could not install flatpak's build dependencies"; exit 1; }; \
      echo "attempt ${attempt} failed (builddep); retrying" >&2; sleep $((attempt * 15)); \
    done; \
    rpmbuild -bb --nocheck --define "_topdir /w/rb" --define "_sourcedir /w/src" \
             --define "dist .fc${FEDORA_VERSION}.pulsar1" flatpak.spec > /w/rpmbuild.log 2>&1 || \
      { tail -60 /w/rpmbuild.log; echo "FATAL: ${NVR} did not rebuild with the extension lock fix"; exit 1; }; \
    grep -q 'pulsar-extension-lock.patch' /w/rpmbuild.log || { echo "FATAL: rpmbuild never applied the patch"; exit 1; }; \
    find /w/rb/RPMS -name '*.rpm' ! -name '*-debug*' ! -name '*-devel-*' ! -name '*-tests-*' -exec cp {} /out/ \; ; \
    ls /out

FROM quay.io/fedora-ostree-desktops/silverblue:${FEDORA_VERSION}
ARG FEDORA_VERSION

# ===========================================================================
# Pulsar -- vanilla.
#
# Branding, fonts, scheduler, papercuts. NO hardware-specific drivers, and
# deliberately NO build secrets: nothing in this file needs the Secure Boot
# signing key, so this image can be built anywhere, including public CI.
#
# NVIDIA lives in Containerfile.nvidia, which derives from this image and is
# the only artifact that touches the MOK private key.
# ===========================================================================

# ---------------------------------------------------------------------------
# Repos: rpmfusion + the updates-archive. The archive is not needed here, but
# the nvidia variant needs it to resolve kernel-devel for this image's exact
# kernel, and enabling it once here keeps the two images on identical repo
# state.
#
# Retried, because this is the first thing in the build that touches a mirror
# and a slow one kills the whole night three minutes in. On 2026-08-12
# mirrors.rpmfusion.org handed the release RPM to mirror.fcix.net, which then
# trickled under librepo's floor -- "Operation too slow. Less than 1000 bytes/
# sec transferred the last 30 seconds", curl error 28 -- and STEP 3 took the
# build down with it. Nothing was wrong with the build or with rpmfusion; one
# mirror out of the redirector's pool was having an evening.
#
# A retry rather than a raised timeout or a pinned mirror. dnf5 re-resolves the
# mirrorlist on each attempt, so attempt two usually lands somewhere else
# entirely, which is the actual fix -- waiting longer on the same bad mirror
# just fails slower. Pinning a mirror trades a transient failure for a
# permanent dependency on someone else's uptime.
#
# THE LAST ATTEMPT GOES TO THE ORIGIN, because on 2026-09-09 the redirector
# never landed anywhere else. All three attempts were handed the same two
# hosts -- mirror.fcix.net timing out, repos.eggycrew.com not resolving --
# while Fedora's own repos, stalled on the same fcix box, walked their
# metalink and recovered. The difference is structural: the repo files
# rpmfusion ships locate packages through a metalink that librepo fails over
# across, but the release RPM itself is a bare URL, and mirrors.rpmfusion.org
# answers a bare URL with ONE GeoIP redirect. There is no pool to re-resolve
# into; a retry through the redirector is the same bad mirror with a pause.
# download1.rpmfusion.org is not a mirror in that pool but the origin the pool
# syncs from -- the host rpmfusion's own repo file names as its baseurl -- so
# it is the documented alternative, reached last so that a nightly build does
# not lean on the origin when the pool is fine.
#
# THE DISK IS CHECKED BEFORE THE MIRROR IS BLAMED, because on 2026-09-01 it
# was not. The build cache volume had reached zero free -- the builder's log
# said `(0 free)` at mount, before anything ran -- and rpm said exactly that,
# "needs 60KB more space on the / filesystem", three times, each time under a
# line from this loop reading "attempt N failed (mirror)" and then
# "rpmfusion release RPMs unreachable after 3 attempts". rpmfusion was fine.
# No retry can add disk, so a full one stops here rather than being reported
# as somebody else's outage. Every retry loop in both Containerfiles carries
# the same check for the same reason, and scripts/build.sh refuses to start a
# build on a filesystem that is already this short.
#
# THE RELEASE RPMS ARE CHECKED BEFORE THEY ARE INSTALLED. They are the trust
# root for everything rpmfusion supplies -- they drop the repo files and the
# keys every later rpmfusion package, the NVIDIA akmod included, is checked
# against -- and dnf does not check the signature of an RPM given as a URL.
# Fetched over https from a GeoIP redirect to whichever mirror, installed
# unchecked, a bad mirror would have chosen the keys. So they are downloaded,
# checked against rpmfusion's keys as FEDORA packages them (distribution-gpg-
# keys comes from Fedora's own signed repos, so the chain starts at the base
# image's trust, not at the mirror), and only then installed. No fingerprint
# is pinned here: rpmfusion keys each Fedora release separately, and a pin
# would be a line to update every six months that Fedora already updates.
#
# `rpmkeys -K` is not enough by itself: on an UNSIGNED package it prints
# "digests OK" and exits 0. Only "signatures OK" in its output means a key
# vouched for the file, so that is what is required.
#
# distribution-gpg-keys STAYS. The base image already ships it, because
# fedora-workstation-repositories requires it, and that package is what
# defines rpmfusion-nonfree-nvidia-driver (plus the Steam and Chrome repos
# GNOME Software offers). Removing the keys removed it as a dependent, and the
# nvidia image then failed on "No matching repositories for
# rpmfusion-nonfree-nvidia-driver" (2026-09-27). The check below keeps that
# from reaching the nvidia build as a mystery. It asks dnf whether the repo is
# DEFINED rather than looking for its file: Fedora 45 moved the package's repo
# files from /etc/yum.repos.d to /usr/share/dnf5/repos.d, and a path test
# failed the first F45 build on a repo that was there all along.
# ---------------------------------------------------------------------------
RUN for attempt in 1 2 3; do \
      host=mirrors.rpmfusion.org; \
      [ "${attempt}" -lt 3 ] || host=download1.rpmfusion.org; \
      dnf5 install -y distribution-gpg-keys fedora-repos-archive && \
      curl -fsSL -o /tmp/rpmfusion-free-release.rpm \
        "https://${host}/free/fedora/rpmfusion-free-release-${FEDORA_VERSION}.noarch.rpm" && \
      curl -fsSL -o /tmp/rpmfusion-nonfree-release.rpm \
        "https://${host}/nonfree/fedora/rpmfusion-nonfree-release-${FEDORA_VERSION}.noarch.rpm" && break; \
      free_kb="$(df -Pk / | awk 'NR==2 {print $4}')"; \
      [ "${free_kb:-0}" -gt 262144 ] || \
        { echo "FATAL: ${free_kb}KB free on /; a full disk is not a mirror" >&2; exit 1; }; \
      [ "${attempt}" -lt 3 ] || { echo "rpmfusion release RPMs unreachable after 3 attempts, the last at the origin ${host}" >&2; exit 1; }; \
      echo "attempt ${attempt} failed (${host}); retrying" >&2; \
      dnf5 clean all >/dev/null 2>&1 || true; \
      sleep $((attempt * 15)); \
    done && \
    for v in free nonfree; do \
      rpm --import "/usr/share/distribution-gpg-keys/rpmfusion/RPM-GPG-KEY-rpmfusion-${v}-fedora-${FEDORA_VERSION}" || exit 1; \
      rpmkeys -K "/tmp/rpmfusion-${v}-release.rpm" | grep -q ': digests signatures OK$' || \
        { echo "FATAL: rpmfusion-${v}-release is not signed by rpmfusion's Fedora ${FEDORA_VERSION} key:" >&2; \
          rpmkeys -Kv "/tmp/rpmfusion-${v}-release.rpm" >&2; exit 1; }; \
    done && \
    dnf5 install -y /tmp/rpmfusion-free-release.rpm /tmp/rpmfusion-nonfree-release.rpm && \
    rm -f /tmp/rpmfusion-*-release.rpm && \
    { rpm -q fedora-workstation-repositories >/dev/null && \
      dnf5 -q repo list --all | awk '{print $1}' | grep -qx rpmfusion-nonfree-nvidia-driver || \
      { echo "FATAL: fedora-workstation-repositories or its rpmfusion-nonfree-nvidia-driver repo is gone; the nvidia image cannot fetch its driver" >&2; exit 1; }; } && \
    dnf5 swap -y ffmpeg-free ffmpeg --allowerasing

# ---------------------------------------------------------------------------
# Hardware video decode on AMD. Fedora builds Mesa with the H.264, HEVC and
# VC-1 VA-API codecs switched off, so on a Radeon every browser video and
# every host-side encode falls back to the CPU. rpmfusion's
# mesa-va-drivers-freeworld is the same Mesa with them on. Flatpak apps are
# unaffected either way -- they use their runtime's Mesa -- so this is for
# Firefox, which is an RPM here, and anything else on the host. Intel and
# NVIDIA decode through their own VA-API drivers and never touch this one.
#
# PINNED TO THE MESA ALREADY INSTALLED, AND SKIPPED WHEN IT CANNOT BE. The
# package requires mesa-filesystem at its own exact version, and rpmfusion
# rebuilds it some hours or days after Fedora ships a Mesa update. Asked for
# by bare name in that window, dnf has two ways out and both are bad: fail the
# night, or -- with updates-archive enabled -- quietly downgrade the whole
# Mesa stack to match. So it is asked for at the installed Mesa's version.
# When rpmfusion has not caught up, that build skips it, says so in the log,
# and the manifest records `fedora` rather than `freeworld`. A night of CPU
# video decode on AMD is a far smaller cost than a night with no build.
#
# Retried like every other rpmfusion fetch, and for the same reason. Missing
# is not retried: an absent version will not appear in the next 45 seconds.
# And NOTHING here fails the build except a full disk. Any other reason the
# install will not go through -- a dependency skew, a Fedora rebuild at the
# same Mesa version that rpmfusion has not matched -- ends in the same skip
# after three attempts. That is the promise above, kept on every path.
# ---------------------------------------------------------------------------
RUN mesa="$(rpm -q --qf '%{VERSION}' mesa-filesystem.x86_64)" && \
    echo "installed Mesa: ${mesa}" && \
    for attempt in 1 2 3; do \
      if dnf5 install -y "mesa-va-drivers-freeworld-${mesa}"; then \
        echo "mesa-va-drivers-freeworld ${mesa}: installed"; break; \
      fi; \
      free_kb="$(df -Pk / | awk 'NR==2 {print $4}')"; \
      [ "${free_kb:-0}" -gt 262144 ] || \
      # (repoquery exits 0 on no match, and rpmfusion unreachable is "no match"
      # unless skip_if_unavailable is off: a mirror blip read as "not built
      # yet" and shipped CPU-only decode with no retry)
        { echo "FATAL: ${free_kb}KB free on /; a full disk is not a mirror" >&2; exit 1; }; \
      if dnf5 repoquery -q --setopt=skip_if_unavailable=False --available "mesa-va-drivers-freeworld" 2>/dev/null | grep -q . && \
         ! dnf5 repoquery -q --setopt=skip_if_unavailable=False --available "mesa-va-drivers-freeworld-${mesa}" 2>/dev/null | grep -q .; then \
        echo "WARNING: rpmfusion has no mesa-va-drivers-freeworld for Mesa ${mesa} yet; AMD video decode stays on the CPU this build" >&2; \
        break; \
      fi; \
      [ "${attempt}" -lt 3 ] || \
        { echo "WARNING: mesa-va-drivers-freeworld ${mesa} would not install after 3 attempts; AMD video decode stays on the CPU this build" >&2; break; }; \
      echo "attempt ${attempt} failed (rpmfusion free); retrying" >&2; \
      sleep $((attempt * 15)); \
    done

# ---------------------------------------------------------------------------
# sched_ext: installed, NOT enabled. Pulsar runs the kernel's own scheduler
# (EEVDF) by default since 2026-11-03, as Fedora and CachyOS do; scx.service
# (scx_bpfland) is an opt-in; its unit file says how to turn it on.
#
# Why off: on a hybrid CPU (275HX, 8 P + 16 E-cores, no SMT) bpfland's default
# spread GNOME Shell over E-cores (66-78% of its time) and animations jumped
# to their end; lavd --autopower compacted the desktop onto E-cores on a light
# load (69-86%, stalls 2-30 per 30 s run to run); stock EEVDF kept it on
# P-cores (15-24%) with 4-5 stalls in both runs, at the same package power
# within noise. The scheduler that had shipped (lavd, then bpfland) was never
# measured against EEVDF before; this was the first time, and it lost.
#
# scx.service carries ConditionPathExists=/sys/kernel/sched_ext. That proves
# the KERNEL supports sched_ext; it does NOT prove a scheduler attached: when
# the unit fails, the kernel keeps running stock EEVDF and NOTHING says so.
# The service can sit there reporting active while sched_ext reads disabled.
# The only honest check is `cat /sys/kernel/sched_ext/state`, which must read
# "enabled" -- which is why greenboot check 20-scx-scheduler.sh reads exactly
# that file.
# ---------------------------------------------------------------------------
#
# Retried for the reason given at the rpmfusion step, and more sharply: a COPR
# is ONE host. Fedora's own repos have a mirror pool librepo fails over across
# -- the 2026-08-12 log shows it walking eleven of them -- but
# copr.fedorainfracloud.org has no alternate to fail over to, so a bad minute
# there is a failed build unless something waits and asks again.
#
# THE COPR'S KEY IS PINNED. A COPR is one person's build project, and dnf
# trusts its key on first sight: whatever pubkey.gpg the server hands over is
# imported and believed. So it is imported here first and must be the key
# this project has always had, the way the mise and NVIDIA keys are. COPR
# keys a project once and keeps that key for years; if it ever does change,
# this stops the build with both fingerprints in the log, and the new one
# goes here only once it has been checked against the project page.
# repo-key.sh checks it is that key ALONE (a bundle with another key beside
# it passed the rpmdb check, and rpm imports every key in one), and the repo
# file then names the local copy: with gpgkey=https://... dnf would fetch
# and trust whatever key the server handed over later, unchecked.
RUN --mount=type=bind,source=scripts/repo-key.sh,target=/run/repo-key.sh \
    for attempt in 1 2 3; do \
      dnf5 install -y 'dnf5-command(copr)' && \
      dnf5 copr enable -y bieszczaders/kernel-cachyos-addons && \
      { key=$(bash /run/repo-key.sh "$(sed -n 's/^gpgkey=//p' /etc/yum.repos.d/*kernel-cachyos-addons*.repo | head -n1)" \
                A98571785D3845AEF14B16B1CDD249F6F4033A98 copr-kernel-cachyos-addons); rc=$?; \
        [ "$rc" != 1 ] || exit 1; [ "$rc" = 0 ]; } && \
      sed -i "s|^gpgkey=.*|gpgkey=file://${key}|" /etc/yum.repos.d/*kernel-cachyos-addons*.repo && \
      dnf5 install -y scx-scheds && break; \
      free_kb="$(df -Pk / | awk 'NR==2 {print $4}')"; \
      [ "${free_kb:-0}" -gt 262144 ] || \
        { echo "FATAL: ${free_kb}KB free on /; a full disk is not a mirror" >&2; exit 1; }; \
      [ "${attempt}" -lt 3 ] || { echo "copr kernel-cachyos-addons unreachable after 3 attempts" >&2; exit 1; }; \
      echo "attempt ${attempt} failed (copr); retrying" >&2; \
      sleep $((attempt * 15)); \
    done

# ---------------------------------------------------------------------------
# System-level capability, not applications.
#
# The line: anything that extends what the OS can DO ships here. Anything you
# merely run is a Flatpak.
#
#   gnome-tweaks    settings surface stock Silverblue does not expose, and
#                   has no Flatpak -- it is part of the "advanced" premise
#   steam-devices   udev rules; a Flatpak Steam cannot install these itself
#   gamemode        host daemon the Flatpak reaches through the portal
#   mangohud        Vulkan layer for native games (Flatpak games use the
#                   org.freedesktop.Platform.VulkanLayer.MangoHud extension)
#   gamescope       micro-compositor for forcing resolution/refresh/frame
#                   caps on misbehaving games; compositing is OS territory
#   distrobox       dev containers with exported binaries -- compilers and
#                   SDKs live in boxes, never in this image
#   android-tools   adb/fastboot udev rules; same logic as steam-devices --
#                   a sandboxed IDE cannot grant itself raw USB access
#   libvirt+qemu    virtualization is a host daemon stack; the GUI (Boxes,
#                   virt-manager) stays a Flatpak
#   greenboot       boot-time health checks with automatic rollback. This is
#                   what turns "the last good version is one reboot away"
#                   from a manual `bootc rollback` into something the
#                   machine does itself --
#                   and a manual rollback is precisely what you CANNOT run
#                   when the deployment you need to escape has no session to
#                   type it in. Checks ship in system_files under
#                   /usr/lib/greenboot/check/; rollback is armed by GRUB's
#                   boot_counter, installed via bootupd (asserted below).
#   urw-base35-     the document font, per zz0-pulsar.gschema.override. Already
#   nimbus-sans     present transitively (libgs requires urw-base35-fonts), and
#                   asked for by name anyway: the desktop's body face should
#                   not ride on ghostscript staying in the Silverblue base, and
#                   the failure mode is silent, because fontconfig SUBSTITUTES
#                   for a family it cannot find rather than erroring. Asserted
#                   below with the other two.
#   dbus-daemon     for dbus-run-session, and nothing else. The stock
#                   Silverblue apps come from Fedora's OCI remote, which only
#                   installs with a session bus to reach flatpak's OCI
#                   authenticator on, and pulsar-flatpaks.service is a system
#                   unit with none. See scripts/flatpak-defaults.sh. The system
#                   bus stays dbus-broker: the package's dbus-daemon.service
#                   ships disabled, and that is asserted below.
#   tmux            for `pulsar agent run --tmux`: one long-lived session per
#                   coding agent, on its own socket (-L pulsar-agents). The
#                   server has to be on the HOST: a pane starts the agent in
#                   the agents box, in the sandbox's podman, or as a native
#                   install, and only the host reaches all three. A server in
#                   a toolbox dies with that box and shares /tmp/tmux-$UID
#                   with every other box's tmux. Its config is
#                   /usr/share/pulsar/agents-tmux.conf.
#   tesseract, zbar for `pulsar screen text|qr` (Super+Print, the command
#                   menu): the text or QR code in an area of the screen, onto
#                   the clipboard. A desktop shortcut runs it in the host
#                   session, so the readers have to be on the host: a toolbox
#                   is not there at login, and an OCR app from Flathub (Frog)
#                   is a window to open, not a key to press. English only
#                   (tesseract-langpack-eng, 4 MB): each other language is
#                   1-15 MB more in every update. With zbar's GraphicsMagick,
#                   about 15 MB in all.
#   fuse, fuse-libs FUSE 2, for AppImages: most still in circulation (the
#                   CurseForge app, for one) load libfuse.so.2 to mount
#                   themselves, and without it they stop at "AppImages require
#                   FUSE to run". Fedora ships only FUSE 3. fuse-libs is the
#                   library; fuse is the setuid fusermount it mounts with.
#                   Both are asserted below.
#   git-credential- git's keyring helper. Without it the only place git can
#   libsecret       keep an HTTPS password (a Bitbucket app password, a
#                   GitHub token) is ~/.git-credentials, in plain text.
#                   /etc/gitconfig makes it the default helper; it talks
#                   Secret Service over D-Bus, which oo7-daemon serves. 20 KB,
#                   and libsecret is already in the base. A helper in a
#                   toolbox cannot serve the host's git, so it ships here.
#                   Asserted below.
#
# `gh` was here once, carried as an admitted exception to the rule above so
# that `pulsar verify` (then `attest`) had its verifier on a fresh install. The exception is
# withdrawn: by its own entry it extended nothing about what the OS can DO and
# worked fine in a distrobox, which is the test every other line here has to
# pass. Verifying is something you do TO this image, from wherever you already
# are, and one convenience is not worth a vendor's client in the base layer.
# `pulsar verify` still prints the exact command; it just no longer pretends
# the tool is the OS's problem. Do not add it back without a reason the rule
# above does not already answer.
# ---------------------------------------------------------------------------
RUN dnf5 install -y \
      greenboot \
      greenboot-default-health-checks \
      gnome-tweaks \
      urw-base35-nimbus-sans-fonts \
      steam-devices \
      gamemode \
      mangohud \
      gamescope \
      distrobox \
      android-tools \
      libvirt \
      qemu-kvm \
      dbus-daemon \
      tmux \
      tesseract \
      tesseract-langpack-eng \
      zbar \
      fuse \
      fuse-libs \
      git-credential-libsecret && \
    { [ -e /usr/lib64/libfuse.so.2 ] && [ -u /usr/bin/fusermount ] || \
      { echo "FATAL: AppImages need libfuse.so.2 and a setuid /usr/bin/fusermount" >&2; ls -l /usr/lib64/libfuse.so.2* /usr/bin/fusermount* >&2; exit 1; }; } && \
    case "$(readlink /etc/systemd/system/dbus.service)" in \
      */dbus-broker.service) echo "system bus: still dbus-broker" ;; \
      *) echo "FATAL: installing dbus-daemon moved the system bus off dbus-broker ($(readlink /etc/systemd/system/dbus.service))"; exit 1 ;; \
    esac

# ---------------------------------------------------------------------------
# Fedora's Background Logo extension paints /usr/share/fedora-logos over the
# bottom-right of the desktop. It ships enabled on Silverblue, and it is not
# this image's brand.
#
# Removed as a PACKAGE, not disabled by gschema. The override in
# zz0-pulsar.gschema.override sets enabled-extensions, but that is only a
# DEFAULT: the moment a session writes its own enabled-extensions to the
# user's dconf -- which happens the first time anyone toggles any extension --
# that list wins and the default is never consulted again. A file that is not
# on disk cannot be enabled by anyone.
# ---------------------------------------------------------------------------
RUN dnf5 remove -y gnome-shell-extension-background-logo || true; \
    if [ -e "/usr/share/gnome-shell/extensions/background-logo@fedorahosted.org" ]; then \
      echo "FATAL: the background-logo extension is still installed"; \
      exit 1; \
    fi; \
    echo "background-logo extension: removed"

# ---------------------------------------------------------------------------
# flatpak, with the extension lock fix built in the flatpak-fix stage (see
# there for the bug and when to drop it). Every flatpak subpackage the base
# has is replaced, not only `flatpak`: they require each other at the exact
# version-release, so a partial swap does not install. rpm, not dnf: the set
# is fixed, and a dependency the rebuild picked up that the image lacks
# should stop the build here, not pull something in.
#
# --nosignature, as for the NVIDIA kmod in Containerfile.nvidia: rpm 6
# refuses a package with no OpenPGP signature, and these were built one stage
# up, so nothing could have signed them. Their digests are still checked. The
# source they came from was checked against Fedora's key in that stage.
# ---------------------------------------------------------------------------
RUN --mount=type=bind,from=flatpak-fix,source=/out,target=/run/flatpak-fix \
    set -eu; \
    if [ -e /run/flatpak-fix/UPSTREAM-FIXED ]; then \
      echo "flatpak-fix: $(cat /run/flatpak-fix/UPSTREAM-FIXED) already locks extensions; keeping it. Drop the flatpak-fix stage."; \
      exit 0; \
    fi; \
    set --; \
    for n in $(rpm -qa --qf '%{NAME}\n' 'flatpak*' | sort -u); do \
      f=$(ls /run/flatpak-fix/"${n}"-[0-9]*.rpm 2>/dev/null || true); \
      [ "$(printf '%s\n' "${f}" | grep -c .)" = 1 ] || { echo "FATAL: flatpak-fix built no single ${n} (found: ${f:-nothing})"; exit 1; }; \
      set -- "$@" "${f}"; \
    done; \
    [ "$#" -gt 0 ] || { echo "FATAL: the base has no flatpak packages to replace"; exit 1; }; \
    rpm -Uvh --nosignature "$@"; \
    rpm -qa --qf '%{NAME} %{RELEASE}\n' 'flatpak*' | while read -r n r; do \
      case "${r}" in *.pulsar1) ;; *) echo "FATAL: ${n} ${r} is not the flatpak-fix build"; exit 1 ;; esac; \
    done; \
    echo "flatpak-fix: $(rpm -q flatpak) (extension lock fix)"

# ---------------------------------------------------------------------------
# Dev layer. Two kinds of thing that genuinely cannot live in a container.
#
#   bpftrace     kernel tracing. A distrobox cannot attach BPF programs to
#   bcc-tools    the host kernel, so these are worthless anywhere but here.
#   sysstat      sar/iostat/pidstat -- the boring numbers you want when the
#                machine is ALREADY misbehaving and you are not going to get
#                a second reproduction.
#   perf         same story, plus a version constraint (below).
#   direnv       per-directory environments; pairs with mise.
#
# perf and kernel-devel are version-coupled to the kernel, so they are asked
# for at the kernel's exact build first. The base can lag the updates repo by
# a whole series: on 2026-11-10 it shipped kernel-core 7.2.15-300 while
# updates carried perf and kernel-devel 7.3.3, and a bare `perf` (with
# kernel-devel as bcc's weak dependency) pulled both from the wrong series.
# The exact builds were in the updates archive. A mismatched kernel-devel is
# also 250 MB that bcc can't use: it builds against the running kernel's
# headers.
#
# The exact build is not always published, though. On 2026-08 the base had
# kernel-core 7.1.5-201 and no perf-7.1.5-201 existed in any repo, archive
# included. So when the exact pair is missing, the install falls back to the
# newest perf and leaves kernel-devel out (only the exact one is of any use),
# and the guard below holds perf to the kernel's SERIES. Z-stream drift
# within a series is harmless (the perf_event ABI is stable across it); a
# different series is what breaks a profile, so 7.1.5 vs 7.1.6 passes and
# 7.2 vs 7.3 fails.
# ---------------------------------------------------------------------------
RUN KVR=$(rpm -q --qf '%{VERSION}-%{RELEASE}' kernel-core) && \
    { dnf5 install -y --enablerepo=updates-archive \
        bpftrace bcc-tools bpftool sysstat direnv \
        "perf-${KVR}" "kernel-devel-${KVR}" || \
      { echo "perf or kernel-devel ${KVR} is not published; taking the newest perf, no kernel-devel" && \
        dnf5 install -y --exclude='kernel-devel*' bpftrace bcc-tools bpftool sysstat direnv perf; }; } && \
    KV=$(rpm -q --qf '%{VERSION}' kernel-core) && \
    PV=$(rpm -q --qf '%{VERSION}' perf) && \
    echo "kernel-core ${KVR} / perf $(rpm -q --qf '%{VERSION}-%{RELEASE}' perf)" && \
    { rpm -q kernel-devel || true; } && \
    if [ "${KV%.*}" != "${PV%.*}" ]; then \
      echo "FATAL: perf ${PV} is from a different kernel series than ${KV}; profiles would be wrong"; exit 1; \
    fi

# ---------------------------------------------------------------------------
# mise: one tool to pin node/python/go/rust per project, so toolchains never
# get layered into this image and Homebrew never has to exist.
#
# It is NOT in Fedora's repos, so this adds mise.jdx.dev as a trust root. That
# is a real supply-chain decision, so it is made explicitly rather than by a
# curl|sh: the signing key's FULL fingerprint is asserted before the repo is
# written, and a swapped or rotated key fails the build instead of quietly
# installing whatever the new key signed. Precedent already set by rpmfusion
# and the cachyos COPR above -- this is the same trade, stated out loud.
# ---------------------------------------------------------------------------
#
# The two network reaches are retried; the fingerprint assertion between them
# is NOT, and that separation is the point. mise.jdx.dev is a single host with
# no mirror, so a transient fetch failure deserves another go -- but a key that
# imported cleanly and turned out to be the WRONG key is a supply-chain answer,
# not a flake, and retrying it three times would only spend more time arriving
# at the same refusal.
# (repo-key.sh retries the fetch, and refuses a key that isn't that one key
# alone; the repo file names the local copy, so dnf never fetches another)
RUN --mount=type=bind,source=scripts/repo-key.sh,target=/run/repo-key.sh \
    key=$(bash /run/repo-key.sh https://mise.jdx.dev/gpg-key.pub 24853EC9F655CE80B48E6C3A8B81C9D17413A06D mise) && \
    printf '[mise]\nname=mise\nbaseurl=https://mise.jdx.dev/rpm/\nenabled=1\ngpgcheck=1\ngpgkey=file://%s\n' "$key" \
      > /etc/yum.repos.d/mise.repo && \
    for attempt in 1 2 3; do \
      dnf5 install -y mise && break; \
      free_kb="$(df -Pk / | awk 'NR==2 {print $4}')"; \
      [ "${free_kb:-0}" -gt 262144 ] || \
        { echo "FATAL: ${free_kb}KB free on /; a full disk is not a mirror" >&2; exit 1; }; \
      [ "${attempt}" -lt 3 ] || { echo "mise.jdx.dev unreachable after 3 attempts" >&2; exit 1; }; \
      echo "attempt ${attempt} failed (mise repo); retrying" >&2; \
      sleep $((attempt * 15)); \
    done

# ---------------------------------------------------------------------------
# gamescale -- run a game at 1x monitor scale so XWayland is handed the panel's
# real mode, then put the desktop back when it exits.
#
# Display configuration is OS territory, and this needs a systemd user unit to
# reconcile a scale left behind by a crash, so it earns a place in the image
# rather than a Flatpak.
#
# Pinned to a TAG, never main: this is a script that rewrites your display
# configuration, and "whatever upstream pushed today" is not a thing to boot
# into. gamescale.sh is checksum-verified against the hash recorded HERE, not
# merely against the SHA256SUMS shipped beside it -- a re-cut release would
# update both, and the point of pinning is that WE decide when the image
# changes.
#
# The extension is fetched from the tag rather than the release, because
# releases deliberately ship only the script (upstream's reasoning: shipping
# more unverifiable pieces is not worth an icon). Fetching by pinned hash is
# what makes that safe to do anyway.
#
# Everything is ALSO staged at /usr/share/pulsar/gamescale/ in the exact
# layout upstream's installer recognises as a checkout -- install.sh beside
# gamescale.sh, with extension/metadata.json under it. That is not a spare
# copy for its own sake:
#
# A Flatpak launcher cannot bind the host's /usr/bin (Flatpak reserves /usr
# for the runtime), but with host-os:ro it sees the host's /usr at
# /run/host/usr. Steam and Faugus get that from pulsar-steam-grants.service,
# with /usr/lib/pulsar/sandbox-bin (below) on their PATH, so they run THIS
# copy and need no install. gamescale 2.0.3 hands the host the /usr path when it
# starts its watchdog from there.
#
# THE BROKER (2.1.0). Inside the sandbox gamescale reaches the host through
# gamescale-broker.socket, a user unit listening at
# ~/.local/state/gamescale/broker.sock (a folder Steam and Faugus are already
# granted): one fixed request per game, validated on the host, and a restore
# when the connection closes. Before it, every host action went through
# flatpak-spawn --host, which needed --talk-name=org.freedesktop.Flatpak, and
# that let anything in Steam (every game and mod) run any host command.
# Upstream ships the units for an OS image to put in /usr/lib/systemd/user,
# with ExecStart=/usr/bin/gamescale; they come from the tag by pinned hash,
# like the extension. Only the socket is enabled (below, --global): the
# template has no [Install], and each connection starts one instance.
#
# Other launchers still go through upstream's installer, which copies into
# ~/.local/bin. Staged here, it runs OFFLINE against these pinned,
# hash-verified files instead of curling main, and `pulsar setup gamescale`
# stays a thin wrapper over upstream's own logic.
# ---------------------------------------------------------------------------
#
# Every fetch goes through get(), which is curl with retries. github.com and
# raw.githubusercontent.com are single origins with no mirror, and there are
# seven round trips here -- seven chances for one blip to cost the build. The
# sha256sum block below is unchanged and still decides what is acceptable, so
# retrying can only affect whether bytes arrive, never which bytes count.
ARG GAMESCALE_VERSION=v2.1.0
ARG GAMESCALE_UUID=gamescale@arclight.digital
RUN set -eux; \
    REL="https://github.com/arclight-digital/gamescale/releases/download/${GAMESCALE_VERSION}"; \
    RAW="https://raw.githubusercontent.com/arclight-digital/gamescale/${GAMESCALE_VERSION}/extension"; \
    UNITS="https://raw.githubusercontent.com/arclight-digital/gamescale/${GAMESCALE_VERSION}/systemd"; \
    SRC="/usr/share/pulsar/gamescale"; \
    EXT="/usr/share/gnome-shell/extensions/${GAMESCALE_UUID}"; \
    mkdir -p "${SRC}/extension/icons" "${SRC}/systemd" "${EXT}/icons"; \
    get() { curl -fsSL --retry 5 --retry-delay 3 --retry-all-errors "$1" -o "$2"; }; \
    get "${REL}/gamescale.sh" "${SRC}/gamescale.sh"; \
    get "${REL}/install.sh"   "${SRC}/install.sh"; \
    get "${RAW}/extension.js"                 "${SRC}/extension/extension.js"; \
    get "${RAW}/metadata.json"                "${SRC}/extension/metadata.json"; \
    get "${RAW}/stylesheet.css"               "${SRC}/extension/stylesheet.css"; \
    get "${RAW}/icons/gamescale-symbolic.svg" "${SRC}/extension/icons/gamescale-symbolic.svg"; \
    get "${RAW}/icons/gamescale.svg"          "${SRC}/extension/icons/gamescale.svg"; \
    get "${UNITS}/gamescale-broker.socket"    "${SRC}/systemd/gamescale-broker.socket"; \
    get "${UNITS}/gamescale-broker@.service"  "${SRC}/systemd/gamescale-broker@.service"; \
    ( cd "${SRC}" && printf '%s\n' \
      "aa6efbb9274f44c8baa5c07c60d473a1a438cba0064f2ad49cd7a493597d54c7  gamescale.sh" \
      "5278afb72c605a92549fb1061288720a626c38f447ef0f4f6a9a24f7b75afe13  install.sh" \
      "79574bc93d698e3493a5ac7a14f5b2d031074fc94582be0fc7b05af6ab240f87  extension/extension.js" \
      "344954db937214c7d1b5d2b7e55dc0ccab794defd747f851e8c6cb8b7fafe337  extension/metadata.json" \
      "7c41ae899869994c5056c2ed6e0ce939c46333e90fe355f26cf7e3e580f79e27  extension/stylesheet.css" \
      "57e345929be538ed1542c5c7b1d7a25b9c8551d3c5de193f4883416ec00ba708  extension/icons/gamescale-symbolic.svg" \
      "ddea876638fca8e25dfd4508385a881e529de9b1c0f4db65585e26aaacdca206  extension/icons/gamescale.svg" \
      "07c5f291933f7bd0b82c4c46d643da26dd343bb1659c78bfe9b9d282875a601e  systemd/gamescale-broker.socket" \
      "13af75b3bb4e7e6a369c288751d572e019bd7c1c13f3a4c1fcc133f10f24f71d  systemd/gamescale-broker@.service" \
      | sha256sum -c - ); \
    install -m 0755 "${SRC}/gamescale.sh" /usr/bin/gamescale; \
    chmod 0755 "${SRC}/install.sh"; \
    install -m 0644 "${SRC}/extension/extension.js" "${SRC}/extension/metadata.json" \
                    "${SRC}/extension/stylesheet.css" "${EXT}/"; \
    install -m 0644 "${SRC}/extension/icons/gamescale-symbolic.svg" \
                    "${SRC}/extension/icons/gamescale.svg" "${EXT}/icons/"; \
    install -m 0644 "${SRC}/systemd/gamescale-broker.socket" \
                    "${SRC}/systemd/gamescale-broker@.service" /usr/lib/systemd/user/; \
    grep -qx 'ExecStart=/usr/bin/gamescale --broker' /usr/lib/systemd/user/gamescale-broker@.service; \
    test "$(jq -r .uuid "${EXT}/metadata.json")" = "${GAMESCALE_UUID}"; \
    SHELL_MAJOR="$(gnome-shell --version | sed 's/[^0-9.]//g' | cut -d. -f1)"; \
    if ! jq -e --arg v "${SHELL_MAJOR}" '."shell-version" | index($v)' "${EXT}/metadata.json" >/dev/null; then \
      echo "FATAL: gamescale ${GAMESCALE_VERSION} does not support GNOME Shell ${SHELL_MAJOR}"; \
      echo "       it declares: $(jq -c '."shell-version"' "${EXT}/metadata.json")"; \
      echo "       a shipped-but-incompatible extension is silently dead in the top bar"; \
      exit 1; \
    fi; \
    gamescale --version >/dev/null 2>&1 || true

# The flatpak-fix build is still the one installed: a dnf step after the swap
# can bring Fedora's flatpak back, which would undo the fix without a word.
RUN --mount=type=bind,from=flatpak-fix,source=/out,target=/run/flatpak-fix \
    set -eu; \
    [ -e /run/flatpak-fix/UPSTREAM-FIXED ] && exit 0; \
    rpm -qa --qf '%{NAME} %{RELEASE}\n' 'flatpak*' | while read -r n r; do \
      case "${r}" in *.pulsar1) ;; *) echo "FATAL: ${n} ${r} replaced the flatpak-fix build after it went in"; exit 1 ;; esac; \
    done

# ===========================================================================
# pulsar: the base ends here.
#
# Above: Fedora, third-party packages and their keys, nothing of Pulsar's
# own. Below: Pulsar's own files and the steps that finish the image with
# them. scripts/assemble builds everything below on top of a published
# image, so a change to Pulsar's software is booted for real (scripts/
# boot-check) without building the base. Nothing below may be needed by a
# step above, and nothing above may read a file of Pulsar's.
# ===========================================================================

# Pulsar's own files, all of them, from the userland stage at the top.
COPY --from=userland / /

# ---------------------------------------------------------------------------
# Can the kernel this image ships actually load a sched_ext scheduler?
#
# `ConditionPathExists=/sys/kernel/sched_ext` proves sched_ext EXISTS. It says
# nothing about whether a BPF scheduler can load, and on Fedora 7.1.5/7.1.6 it
# cannot: 38 scx kfuncs publish the implicit 'struct bpf_prog_aux *' in their
# BTF prototypes, so every scheduler dies with 'func_proto incompatible with
# vmlinux'. Asking at build time turns a boot-time mystery into a build log
# line, and drops the marker scx.service conditions on.
#
# Deliberately not fatal when the answer is "no" -- a kernel that cannot run
# sched_ext is a fine machine, just a machine on EEVDF. It IS fatal when the
# answer cannot be determined, because shipping an image whose scheduler
# behaviour nobody can explain is the failure this whole gate exists to stop.
# ---------------------------------------------------------------------------
RUN chmod 0755 /usr/libexec/pulsar/check-scx-btf.sh && \
    mkdir -p /usr/lib/pulsar && \
    if /usr/libexec/pulsar/check-scx-btf.sh --image; then \
      touch /usr/lib/pulsar/scx-supported; \
      echo "scx: kernel BTF is clean, scx.service can be enabled"; \
    else \
      rc=$?; \
      if [ "${rc}" != "1" ]; then \
        echo "FATAL: could not determine whether this kernel can load sched_ext (exit ${rc})"; \
        exit 1; \
      fi; \
      echo "scx: this kernel cannot load a BPF scheduler; scx.service would be skipped"; \
    fi

# ---------------------------------------------------------------------------
# gg and ggm -- the Steam launch options:  gg %command%  /  ggm %command%
#
# gg runs `gamescale <flags> gamemoderun <game>`, forwarding leading flags to
# gamescale (gg -x %command%); ggm is gg -m, the MangoHud overlay. The scripts
# say why the order and the flag parsing are what they are.
#
# Flatpak Steam and Faugus reach these through /usr/lib/pulsar/sandbox-bin:
# relative links to /usr/bin, which resolve inside the sandbox too, at
# /run/host/usr (see gamescale above). Only these three, so the grant puts
# nothing else from the host on their PATH. Other Flatpak launchers get copies in
# ~/.local/bin from `pulsar setup gamescale`, made from THESE files. Inside
# the sandbox gamemoderun is the Flatpak runtime's own, which reaches the
# host's gamemoded through the portal; nothing here has to provide it.
#
# No Fedora package ships /usr/bin/gg or /usr/bin/ggm today. If one ever
# does, this would silently replace it, so the build stops instead.
# ---------------------------------------------------------------------------
RUN set -eu; \
    for w in gg ggm; do \
      if rpm -qf "/usr/bin/${w}" >/dev/null 2>&1; then \
        echo "FATAL: $(rpm -qf "/usr/bin/${w}") now owns /usr/bin/${w}; Pulsar's ${w} would overwrite it"; exit 1; \
      fi; \
    done; \
    chmod 0755 /usr/bin/gg /usr/bin/ggm; \
    bash -n /usr/bin/gg; bash -n /usr/bin/ggm; \
    install -d -m 0755 /usr/lib/pulsar/sandbox-bin; \
    for w in gg ggm gamescale; do \
      ln -sfn "../../../bin/${w}" "/usr/lib/pulsar/sandbox-bin/${w}"; \
      test -x "/usr/lib/pulsar/sandbox-bin/${w}" || \
        { echo "FATAL: sandbox-bin/${w} does not reach /usr/bin/${w}; Flatpak Steam would not find it"; exit 1; }; \
    done

# No GUI apps are layered here. Apps are Flatpaks; this image is the OS.
#
# Flathub, unfiltered -- Fedora ships a filtered remote. Shipped as a
# preconfigured remote (etc/flatpak/remotes.d/ in the overlay below), NOT via
# `flatpak remote-add`: remote-add writes /var/lib/flatpak, and /var content
# from an image seeds first boot only, so it never reliably survived a rebase.
# A remotes.d file lives in /etc, which ostree merges into existing systems
# too -- this fixes rebases, not just fresh installs.
#
# The same /var constraint is why the DEFAULT apps are not baked either: the
# image carries only a list (/usr/share/pulsar/flatpaks.list, in the overlay)
# and pulsar-flatpaks.service installs it on the first boot that can reach
# flathub, stamping /var/lib/pulsar so user removals stick afterwards.
# `sudo pulsar setup apps` is the same script run on demand.

# ---------------------------------------------------------------------------
# Branding + config overlay. system_files/ mirrors / exactly.
#
# Also carries /etc/pki/pulsar/MOK.der -- the PUBLIC half of the keypair the
# nvidia variant signs modules with. It is public, so it is a plain committed
# file, and it ships in BOTH variants so a Secure Boot machine can enroll it
# BEFORE rebasing onto nvidia:
#   sudo mokutil --import /etc/pki/pulsar/MOK.der
# ---------------------------------------------------------------------------

# Plymouth: inherit Fedora's spinner assets, then let our own watermark and
# .plymouth config (copied above) override them.
# The || true is load-bearing: cp -n exits nonzero when it SKIPS a file, and
# it always skips watermark.png, which the overlay shipped first. But that
# tolerance would also hide the spinner theme disappearing from a future base
# image, leaving a splash with no throbber, discovered only at boot -- so
# assert the source exists before tolerating the copy's exit code.
RUN [ -f /usr/share/plymouth/themes/spinner/throbber-0001.png ] || \
      { echo "FATAL: base image no longer ships the spinner theme assets"; exit 1; }; \
    cp -n /usr/share/plymouth/themes/spinner/*.png \
          /usr/share/plymouth/themes/pulsar/ 2>/dev/null || true

# Fedora's logo, asked for by name, is Pulsar's. GNOME Initial Setup -- the
# first screen of every new install -- does not read os-release's LOGO: it
# hardcodes one per distro ID (fedora -> fedora-logo-icon), and ID stays
# "fedora". So fedora-logos' sized PNGs of that name go, and Pulsar's mark
# takes the name as the one scalable icon. Asserted: a future fedora-logos
# that moves or renames it must fail the build, not quietly bring it back.
RUN ls /usr/share/icons/hicolor/*/apps/fedora-logo-icon.* >/dev/null 2>&1 || \
      { echo "FATAL: no fedora-logo-icon to replace: check Initial Setup's logo by hand"; exit 1; }; \
    rm -f /usr/share/icons/hicolor/*/apps/fedora-logo-icon.* && \
    cp /usr/share/icons/hicolor/scalable/apps/pulsar-logo-icon.svg \
       /usr/share/icons/hicolor/scalable/apps/fedora-logo-icon.svg && \
    gtk-update-icon-cache -f -q /usr/share/icons/hicolor && \
    [ "$(ls /usr/share/icons/hicolor/*/apps/fedora-logo-icon.* | wc -l)" = 1 ]

# ---------------------------------------------------------------------------
# Version stamp. CI passes the build version; a local build leaves it empty and
# keeps the plain "Pulsar 44", so ./scripts/build.sh needs no arguments.
#
# PRETTY_NAME is the whole mechanism: ostree composes each BLS entry title as
# PRETTY_NAME + " (ostree:N)". That is why a stock entry reads "Fedora Linux
# 44.20260804.0 (Silverblue)" while ours read "Pulsar 44" -- the version was
# never in the string. Setting it here is what puts it in the boot menu, and
# the same value goes on the image label so `bootc status` agrees with GRUB.
#
# VERSION_ID is the Fedora release, which is also what stock Fedora does: it
# keeps VERSION_ID=44 and puts the datestamp only in VERSION and PRETTY_NAME.
# VERSION_ID is the field third-party scripts compare numerically, for the
# same reason ID stays "fedora" in os-release itself.
#
# The Fedora fields are WRITTEN HERE from the release the base image actually
# is (rpm's %fedora), not kept as literals in system_files' copy. That copy
# said 44 by hand, and the first Fedora 45 build stopped on it: a value typed
# into the overlay is a value someone has to remember every six months, while
# the base already knows. FEDORA_VERSION must agree with it, or the build
# argument and the image are describing two different releases.
# ---------------------------------------------------------------------------
#
# Two numbers, two jobs. PULSAR_VERSION is the BUILD (44.YYYYMMDD.N): what
# bootc, the update check and the gate track, and it moves every night with
# whatever Silverblue ships. /usr/share/pulsar/release is the RELEASE,
# YY.M.N -- the year, the month, and that month's release number (26.9.1:
# the themes and glass) -- which moves only when Pulsar's own features do.
# PRETTY_NAME -- the boot menu and Settings' About -- names it in full,
# "Pulsar 26.9.1", with the build beside it; so do the tools (PULSAR_RELEASE,
# the manifest, pulsar manifest and doctor).
# ---------------------------------------------------------------------------
ARG PULSAR_VERSION=""
RUN rel=$(cat /usr/share/pulsar/release) && \
    printf '%s' "${rel}" | grep -qxE '[0-9]{2}\.([1-9]|1[0-2])\.[1-9][0-9]*' || \
      { echo "FATAL: /usr/share/pulsar/release is '${rel}', not YY.M.N (26.9.1)"; exit 1; }; \
    fed=$(rpm -E %fedora) && \
    [ "${fed}" = "${FEDORA_VERSION}" ] || \
      { echo "FATAL: the base image is Fedora ${fed}, but FEDORA_VERSION is '${FEDORA_VERSION}'"; exit 1; }; \
    sed -i \
      -e "s|^VERSION=.*|VERSION=\"${fed}\"|" \
      -e "s|^VERSION_ID=.*|VERSION_ID=${fed}|" \
      -e "s|^CPE_NAME=.*|CPE_NAME=\"cpe:/o:fedoraproject:fedora:${fed}\"|" \
      -e '/^PULSAR_RELEASE=/d' \
      -e "s|^PRETTY_NAME=.*|PRETTY_NAME=\"Pulsar ${rel}\"|" \
      /usr/lib/os-release && \
    echo "PULSAR_RELEASE=\"${rel}\"" >> /usr/lib/os-release; \
    if [ -n "${PULSAR_VERSION}" ]; then \
      sed -i \
        -e "s|^VERSION=.*|VERSION=\"${PULSAR_VERSION}\"|" \
        -e "s|^PRETTY_NAME=.*|PRETTY_NAME=\"Pulsar ${rel} (${PULSAR_VERSION})\"|" \
        /usr/lib/os-release; \
    fi; \
    grep -E '^(VERSION|VERSION_ID|PRETTY_NAME|CPE_NAME)=' /usr/lib/os-release; \
    ( . /usr/lib/os-release && [ "${VERSION_ID}" = "${fed}" ] && [ "${CPE_NAME##*:}" = "${fed}" ] ) || \
      { echo "FATAL: os-release's VERSION_ID or CPE_NAME is not Fedora ${fed}; numeric comparisons and CPE matching break"; exit 1; }

# ID stays `fedora`, deliberately: dnf's $releasever, some flatpak remote
# filtering, and a pile of third-party scripts key off it. Bazzite and Bluefin
# keep it too. Change NAME/PRETTY_NAME/VARIANT in system_files, not ID.
#
# That explanation used to be a comment inside os-release itself, which cost an
# ISO build to discover: bootc-image-builder's parser skips blank lines but has
# no comment handling at all, so any line without an `=` is fatal --
# `readOSRelease: invalid input`, with no hint which line. The os-release spec
# does allow comments; bib does not. So the file stays strictly KEY=VALUE and
# this asserts it, unconditionally, rather than trusting the next editor to
# remember.
RUN bad=$(grep -vE '^[[:space:]]*$' /usr/lib/os-release | grep -vE '^[A-Z0-9_]+=' || true); \
    if [ -n "${bad}" ]; then \
      echo "FATAL: /usr/lib/os-release has lines that are not KEY=VALUE:"; \
      echo "${bad}"; \
      echo "       bootc-image-builder rejects these and the ISO build dies with"; \
      echo "       'readOSRelease: invalid input'. Comments belong in the Containerfile."; \
      exit 1; \
    fi; \
    echo "os-release: $(grep -cE '^[A-Z0-9_]+=' /usr/lib/os-release) keys, no stray lines"
LABEL org.opencontainers.image.version="${PULSAR_VERSION}"

# ---------------------------------------------------------------------------
# The pulsar CLI, and the manifest it prints.
#
# The SBOM generator is shared with CI rather than reimplemented: the same
# script describes a container image there and the running system here, so the
# two can never disagree about what a package version looks like.
#
# There is deliberately NO baked sbom.spdx.json. A file inside the image cannot
# describe the image that contains it -- adding it changes what it describes.
# `pulsar sbom` reads the live rpm database instead, which is the same source
# and is correct by construction; the published per-build copies live in R2.
#
# The scheduler row names the scheduler that RUNS by default: EEVDF, the
# kernel's own (scx.service is opt-in). The sched_ext row says whether the
# opt-in can work on this kernel (check-scx-btf.sh above stages
# scx-supported). Rows that read as a failure get read as one, including on
# the site, which prints this file: it once said scx_bpfland beside
# "scheduler_btf: malformed".
# ---------------------------------------------------------------------------
ARG PULSAR_CHANGELOG_URL="https://getpulsar.dev/changelog.json"
# The release notes, for the welcome's What's New page (pulsar_whats_new.py
# reads the section for /usr/share/pulsar/release out of them).
# The screen reader, the command menu and the shortcuts that open them (see
# the tesseract/zbar entry in the package list, and pulsar-shortcuts.service).
# Discord presence for Flatpak Discord (see pulsar-presence.service).
RUN chmod 0755 /usr/bin/pulsar /usr/libexec/pulsar/rpm-sbom.sh \
      /usr/libexec/pulsar/flatpak-defaults.sh \
      /usr/libexec/pulsar/gamemode-group.sh \
      /usr/libexec/pulsar/alive-timeout.sh \
      /usr/libexec/pulsar/pulsar-agent-gate \
      /usr/libexec/pulsar/pulsar-mcp \
      /usr/libexec/pulsar/steam-gpu-watch.sh \
      /usr/libexec/pulsar/pulsar-screen /usr/libexec/pulsar/pulsar-menu /usr/libexec/pulsar/pulsar-shortcuts \
      /usr/libexec/pulsar/doc-portal-watch.sh \
      /usr/libexec/pulsar/pulsar-presence \
      /usr/libexec/pulsar/steam-grants.sh \
      /usr/libexec/pulsar/pulsar-esp-fallback && \
    grep -qvE '^\s*(#|$)' /usr/share/pulsar/flatpaks.list || \
      { echo "FATAL: flatpaks.list ships no apps; pulsar-flatpaks.service would fail on every boot forever"; exit 1; } && \
    mkdir -p /usr/share/pulsar && \
    jq -n \
      --arg image     "pulsar" \
      --arg variant   "vanilla" \
      --arg version   "${PULSAR_VERSION:-${FEDORA_VERSION}}" \
      --arg release   "$(cat /usr/share/pulsar/release)" \
      --arg base      "fedora-silverblue:${FEDORA_VERSION}" \
      --arg built     "$(date -u +%Y-%m-%dT%H:%M:%SZ)" \
      --arg kernel    "$(rpm -q --qf '%{VERSION}-%{RELEASE}.%{ARCH}' kernel-core)" \
      --arg scheduler "eevdf" \
      --arg scx       "$([ -e /usr/lib/pulsar/scx-supported ] && echo "opt-in (scx.service)" || echo "off: this kernel can't load it")" \
      --arg gamescope "$(rpm -q --qf '%{VERSION}-%{RELEASE}' gamescope)" \
      --arg gamemode  "$(rpm -q --qf '%{VERSION}-%{RELEASE}' gamemode)" \
      --arg mangohud  "$(rpm -q --qf '%{VERSION}-%{RELEASE}' mangohud)" \
      --arg mesa      "$(rpm -q --qf '%{VERSION}-%{RELEASE}' mesa-dri-drivers)" \
      --arg mesava    "$(rpm -qa --qf '%{VERSION}' mesa-va-drivers-freeworld)" \
      --arg gamescale "${GAMESCALE_VERSION}" \
      --arg changelog "${PULSAR_CHANGELOG_URL}" \
      '{image:$image, variant:$variant, release:$release, version:$version, base:$base, built:$built, \
        kernel:$kernel, \
        components:{scheduler:$scheduler, sched_ext:$scx, \
                    gamescope:$gamescope, gamemode:$gamemode, mangohud:$mangohud, \
                    mesa:$mesa, \
                    mesa_va:(if $mesava == "" then "fedora" else "freeworld" end), \
                    gamescale:$gamescale}, \
        changelog_url:$changelog}' \
      > /usr/share/pulsar/manifest.json && \
    jq -e '.release and .version and .kernel and .components.scheduler' /usr/share/pulsar/manifest.json >/dev/null && \
    pulsar --version && \
    { pulsar agent guide | grep -q 'pulsar doctor --json' || \
      { echo "FATAL: /usr/share/pulsar/AGENTS.md is missing or gutted; an agent told to read it would learn nothing about this machine"; exit 1; }; } && \
    { python3 -c 'import sys; compile(open(sys.argv[1]).read(), sys.argv[1], "exec")' /usr/libexec/pulsar/pulsar-agent-gate || \
      { echo "FATAL: pulsar-agent-gate does not compile; a sandboxed agent could neither push nor pull"; exit 1; }; } && \
    { printf '%s\n' '{"jsonrpc":"2.0","id":1,"method":"tools/list"}' | pulsar mcp | grep -q '"name": "doctor"' || \
      { echo "FATAL: pulsar mcp does not list its tools; every agent it is registered with would show it broken"; exit 1; }; } && \
    for t in jq skopeo notify-send; do \
      command -v "$t" >/dev/null || \
        { echo "FATAL: ${t} is gone from the base image; pulsar-update-check.timer would fail every six hours and this system would go stale in silence, which is the exact failure it exists to prevent"; exit 1; }; \
    done && \
    echo "update check: jq / skopeo / notify-send present" && \
    for t in flatpak dbus-run-session gdbus; do \
      command -v "$t" >/dev/null || \
        { echo "FATAL: ${t} is missing; pulsar-flatpaks.service could not install the Silverblue apps from the fedora OCI remote and would retry every 120s forever"; exit 1; }; \
    done && \
    echo "default flatpaks: flatpak / dbus-run-session / gdbus present"

# ---------------------------------------------------------------------------
# Theme engine: one command re-colours the desktop -- libadwaita and GTK3
# apps, Ptyxis, btop, Text Editor, the top bar and quick settings, and the
# wallpaper -- and `pulsar theme revert` puts stock GNOME back. On by default:
# pulsar-theme-init.service applies the Pulsar theme once per account on first
# login, and leaves an account that already has its own look alone. The whole
# design, and what each piece is for, is in docs/theming.md.
#
# The overlay above already landed the themes, templates, extension, units
# and zz1 override (which only enables the extension: the theme's colours are
# written per account by init, never as image defaults, so an account init
# leaves alone keeps its own look); this installs the two executables, turns the rendered
# wallpapers into JPEG XL, and asserts every piece that could otherwise fail
# by silently doing nothing.
#
# Wallpapers: scripts/build.sh renders them as PNG on the builder (there is no
# GL stack in here), cjxl converts them at quality 99 and the PNGs go. cjxl
# is downloaded with libjxl-utils at the image's own libjxl version and
# unpacked into scratch, never installed, so the package set cannot move
# under it (the login step below says why). q99 is
# about 1.2 MB against a 3.7 MB PNG. Measured on Phosphor's Nebula: q97 (0.65 MB)
# kept only ~60% of the grain in the dark gradients, and that grain is also
# the dither, so they banded again on screen; q99 keeps ~90%, and the shaders
# add a +-1-step triangular dither on top. q90 strips it and blocks.
# The brand renders (/usr/share/backgrounds/pulsar) go the same way, 16 of them
# at 3840x2160 (~4 MB each as PNG). Accounts keep whatever path they saved --
# a theme set before this, a pick in Settings -- so every old name stays as a
# link: pulsar-<look>-<variant>.png to its .jxl (glycin reads the content, not
# the extension), and Silk's names to Nebula's, the look's name since
# 2026-09-29, in the brand set and in each theme's backgrounds/.
# GNOME 50 reads .jxl natively (glycin-jxl), and ships its own wallpapers as
# .jxl. A --no-wallpapers build has no renders: that is fine, the engine falls
# back to the brand wallpapers, so it is announced rather than fatal.
#
# adw-gtk3 is what lets GTK3 apps take the palette at all: stock Adwaita GTK3
# reads different colour names and no light/dark pairing.
#
# vte291-gtk4 and gtksourceview5: pulsar-agents' terminal and diff view.
# ---------------------------------------------------------------------------
RUN set -eu; \
    chmod 0755 /usr/libexec/pulsar/pulsar-theme /usr/libexec/pulsar/pulsar-theme-picker /usr/libexec/pulsar/pulsar-welcome /usr/libexec/pulsar/pulsar-settings /usr/libexec/pulsar/pulsar-agents; \
    free_kb=$(df --output=avail -k / | tail -1); \
    [ "${free_kb}" -gt 1048576 ] || \
      { echo "FATAL: ${free_kb}KB free on /; a full disk is not a mirror" >&2; exit 1; }; \
    dnf5 install -y adw-gtk3-theme vte291-gtk4 gtksourceview5; \
    before="$(rpm -qa | sort)"; \
    jxl="$(rpm -q --qf '%{VERSION}-%{RELEASE}' libjxl.x86_64)"; \
    jw="$(mktemp -d)"; \
    mkdir "${jw}/rpm" "${jw}/tools"; \
    dnf5 download -y --enablerepo=updates-archive --destdir="${jw}/rpm" "libjxl-utils-${jxl}.x86_64"; \
    fkey="$(rpm -ql fedora-gpg-keys | grep -m1 "/RPM-GPG-KEY-fedora-$(rpm -E %fedora)-primary$")" || fkey=""; \
    [ -f "${fkey}" ] && rpm --import "${fkey}" && \
    rpmkeys -K "${jw}/rpm/libjxl-utils-${jxl}.x86_64.rpm" | grep -q ': digests signatures OK$' || \
      { echo "FATAL: libjxl-utils-${jxl}.x86_64.rpm is not signed by Fedora's key; dnf5 download doesn't check, so this does:" >&2; \
        rpmkeys -Kv "${jw}/rpm/libjxl-utils-${jxl}.x86_64.rpm" >&2; exit 1; }; \
    ( cd "${jw}/tools" && rpm2cpio "${jw}/rpm/libjxl-utils-${jxl}.x86_64.rpm" | cpio -idm --quiet ./usr/bin/cjxl ); \
    PATH="${jw}/tools/usr/bin:${PATH}"; \
    cjxl --version >/dev/null || \
      { echo "FATAL: cjxl from libjxl-utils-${jxl} does not run against the image's libjxl"; exit 1; }; \
    n=0; \
    for png in /usr/share/pulsar/themes/*/backgrounds/*.png; do \
      [ -e "${png}" ] || continue; \
      cjxl -q 99 --quiet "${png}" "${png%.png}.jxl"; \
      [ -s "${png%.png}.jxl" ] || { echo "FATAL: cjxl wrote nothing for ${png}"; exit 1; }; \
      rm -f "${png}"; \
      n=$((n + 1)); \
    done; \
    b=0; \
    for png in /usr/share/backgrounds/pulsar/pulsar-*.png; do \
      [ -f "${png}" ] && [ ! -L "${png}" ] || continue; \
      cjxl -q 99 --quiet "${png}" "${png%.png}.jxl"; \
      [ -s "${png%.png}.jxl" ] || { echo "FATAL: cjxl wrote nothing for ${png}"; exit 1; }; \
      rm -f "${png}"; \
      ln -s "$(basename "${png%.png}.jxl")" "${png}"; \
      b=$((b + 1)); \
    done; \
    rm -rf "${jw}"; \
    [ "$(rpm -qa | sort)" = "${before}" ] || \
      { echo "FATAL: converting the wallpapers changed the package set:"; diff <(echo "${before}") <(rpm -qa | sort); exit 1; }; \
    for v in dark light; do \
      ln -sfn "pulsar-nebula-${v}.jxl" "/usr/share/backgrounds/pulsar/pulsar-silk-${v}.png"; \
      for d in /usr/share/pulsar/themes/*/backgrounds; do \
        if [ -e "${d}/nebula-${v}.jxl" ]; then ln -sfn "nebula-${v}.jxl" "${d}/silk-${v}.jxl"; fi; \
      done; \
    done; \
    echo "brand wallpapers: ${b} converted to JPEG XL q99, the old .png names kept as links"; \
    if find /usr/share/backgrounds/pulsar -type f -name '*.png' | grep -q .; then \
      echo "FATAL: PNG renders left under /usr/share/backgrounds/pulsar; only .jxl is meant to ship"; exit 1; \
    fi; \
    if [ "${b}" -gt 0 ] && [ ! -s /usr/share/backgrounds/pulsar/pulsar-silk-dark.png ]; then \
      echo "FATAL: pulsar-silk-dark.png does not resolve; every account that saved it would lose its wallpaper"; exit 1; \
    fi; \
    if [ "${n}" -eq 0 ]; then \
      echo "theme wallpapers: none rendered (--no-wallpapers build); themes fall back to the brand pair"; \
    else \
      echo "theme wallpapers: ${n} converted to JPEG XL q99 ($(du -sh /usr/share/pulsar/themes | cut -f1) of themes)"; \
    fi; \
    if find /usr/share/pulsar/themes -name '*.png' | grep -q .; then \
      echo "FATAL: PNG renders left under /usr/share/pulsar/themes; only .jxl is meant to ship"; exit 1; \
    fi; \
    for t in gtk4.css gtk3.css ptyxis.palette gtksourceview.xml gnome-shell.css btop.theme; do \
      [ -s "/usr/share/pulsar/theme/templates/${t}" ] || \
        { echo "FATAL: theme template ${t} is missing; every 'pulsar theme set' would die rendering it"; exit 1; }; \
    done; \
    themes=$(find /usr/share/pulsar/themes -name theme.toml | wc -l); \
    [ "${themes}" -ge 16 ] || \
      { echo "FATAL: only ${themes} themes under /usr/share/pulsar/themes"; exit 1; }; \
    if /usr/libexec/pulsar/pulsar-theme list | grep -q '^!'; then \
      /usr/libexec/pulsar/pulsar-theme list; echo "FATAL: a shipped theme does not parse"; exit 1; \
    fi; \
    /usr/libexec/pulsar/pulsar-theme audit || \
      { echo "FATAL: a shipped theme fails the WCAG AA contrast audit above"; exit 1; }; \
    [ -d /usr/share/themes/adw-gtk3 ] && [ -d /usr/share/themes/adw-gtk3-dark ] || \
      { echo "FATAL: adw-gtk3 is not installed; GTK3 apps would silently keep stock colours"; exit 1; }; \
    EXT=/usr/share/gnome-shell/extensions/pulsar-theme@arclight.digital; \
    test "$(jq -r .uuid "${EXT}/metadata.json")" = pulsar-theme@arclight.digital; \
    SHELL_MAJOR="$(gnome-shell --version | sed 's/[^0-9.]//g' | cut -d. -f1)"; \
    jq -e --arg v "${SHELL_MAJOR}" '."shell-version" | index($v)' "${EXT}/metadata.json" >/dev/null || \
      { echo "FATAL: the pulsar-theme extension does not declare GNOME Shell ${SHELL_MAJOR}"; \
        echo "       it declares: $(jq -c '."shell-version"' "${EXT}/metadata.json")"; \
        echo "       an extension that does not declare the running Shell is never loaded, and every theme loses its top bar"; \
        echo "       bump shell-version only after tests/theme-gate/gate.sh passes on the new Shell"; exit 1; }; \
    setters=$(grep -l '^enabled-extensions=' /usr/share/glib-2.0/schemas/*pulsar*.gschema.override | wc -l); \
    [ "${setters}" -eq 1 ] || \
      { echo "FATAL: ${setters} Pulsar overrides set org.gnome.shell enabled-extensions; exactly one may, or the last file silently wins"; exit 1; }; \
    rm -rf /tmp/schemas && mkdir /tmp/schemas && \
    glib-compile-schemas --targetdir=/tmp/schemas /usr/share/glib-2.0/schemas && \
    ext=$(HOME=/tmp GSETTINGS_SCHEMA_DIR=/tmp/schemas gsettings get org.gnome.shell enabled-extensions) && \
    fx=$(HOME=/tmp GSETTINGS_SCHEMA_DIR=/tmp/schemas gsettings get org.gnome.shell.extensions.pulsar-theme glass) || \
      { echo "FATAL: the pulsar-theme extension's settings schema does not compile; its prefs and Pulsar Settings' effects would crash"; exit 1; }; \
    rm -rf /tmp/schemas; \
    for u in gamescale@arclight.digital pulsar-theme@arclight.digital; do \
      case "${ext}" in *"'${u}'"*) ;; *) echo "FATAL: ${u} is not in the default enabled-extensions (${ext})"; exit 1 ;; esac; \
    done; \
    desktop-file-validate /usr/share/applications/digital.arclight.Pulsar.ThemePicker.desktop; \
    desktop-file-validate /usr/share/applications/digital.arclight.Pulsar.Welcome.desktop; \
    desktop-file-validate /usr/share/applications/digital.arclight.Pulsar.Settings.desktop; \
    echo "theme engine: $(/usr/libexec/pulsar/pulsar-theme list | wc -l) themes, audit clean, extension declares Shell ${SHELL_MAJOR}"

# ---------------------------------------------------------------------------
# The login screen in Pulsar's colors. GDM runs its own Shell with the stock
# stylesheet and no extensions, so the theme engine never reaches it: its
# ground was stock's #222226. scripts/pulsar-login-css takes stock's own
# login and lock rules and swaps only their colors for the Pulsar theme's
# dark palette, and the result is appended to both of stock's sheets inside
# gnome-shell-theme.gresource. Structure stays GNOME's. After every package
# change, so the resource is the Shell that ships. The resource tools,
# gresource and glib-compile-resources, live in glib2-devel. It is downloaded,
# never installed: installing it pulled libmount-devel and friends at the
# newest util-linux, which upgraded the base's util-linux under the image
# (44.20261029.0). The two tools are unpacked into this step's scratch and run
# against the image's own glib2, at the same version.
# ---------------------------------------------------------------------------
COPY scripts/pulsar-login-css /tmp/pulsar-login-css
RUN set -eu; \
    res=/usr/share/gnome-shell/gnome-shell-theme.gresource; \
    before="$(rpm -qa | sort)"; \
    glib="$(rpm -q --qf '%{VERSION}-%{RELEASE}' glib2.x86_64)"; \
    w="$(mktemp -d)"; \
    mkdir "${w}/rpm" "${w}/tools"; \
    dnf5 download -y --enablerepo=updates-archive --destdir="${w}/rpm" "glib2-devel-${glib}.x86_64"; \
    fkey="$(rpm -ql fedora-gpg-keys | grep -m1 "/RPM-GPG-KEY-fedora-$(rpm -E %fedora)-primary$")" || fkey=""; \
    [ -f "${fkey}" ] && rpm --import "${fkey}" && \
    rpmkeys -K "${w}/rpm/glib2-devel-${glib}.x86_64.rpm" | grep -q ': digests signatures OK$' || \
      { echo "FATAL: glib2-devel-${glib}.x86_64.rpm is not signed by Fedora's key; dnf5 download doesn't check, so this does:" >&2; \
        rpmkeys -Kv "${w}/rpm/glib2-devel-${glib}.x86_64.rpm" >&2; exit 1; }; \
    ( cd "${w}/tools" && rpm2cpio "${w}/rpm/glib2-devel-${glib}.x86_64.rpm" | \
        cpio -idm --quiet ./usr/bin/gresource ./usr/bin/glib-compile-resources ); \
    PATH="${w}/tools/usr/bin:${PATH}"; \
    gresource help >/dev/null && glib-compile-resources --version >/dev/null || \
      { echo "FATAL: the resource tools from glib2-devel-${glib} do not run against the image's glib2"; exit 1; }; \
    for f in $(gresource list "${res}"); do \
      mkdir -p "${w}$(dirname "${f}")"; \
      gresource extract "${res}" "${f}" > "${w}${f}"; \
    done; \
    t="${w}/org/gnome/shell/theme"; \
    [ -s "${t}/gnome-shell-dark.css" ] && [ -s "${t}/gnome-shell-light.css" ] || \
      { echo "FATAL: the Shell's theme resource no longer has gnome-shell-dark.css and -light.css"; exit 1; }; \
    python3 /tmp/pulsar-login-css "${t}/gnome-shell-dark.css" /usr/share/pulsar/themes/pulsar/theme.toml > "${w}/login.css"; \
    grep -q '^#lockDialogGroup {' "${w}/login.css" || \
      { echo "FATAL: no #lockDialogGroup rule came out of stock's sheet; the login ground stays grey"; exit 1; }; \
    for v in dark light; do cat "${w}/login.css" >> "${t}/gnome-shell-${v}.css"; done; \
    { echo '<?xml version="1.0" encoding="UTF-8"?><gresources><gresource prefix="/">'; \
      gresource list "${res}" | sed 's|^/\(.*\)|<file>\1</file>|'; \
      echo '</gresource></gresources>'; } > "${w}/theme.gresource.xml"; \
    n_before="$(gresource list "${res}" | wc -l)"; \
    glib-compile-resources --sourcedir="${w}" --target="${res}" "${w}/theme.gresource.xml"; \
    [ "$(gresource list "${res}" | wc -l)" = "${n_before}" ] || \
      { echo "FATAL: the rebuilt theme resource lost files"; exit 1; }; \
    gresource extract "${res}" /org/gnome/shell/theme/gnome-shell-dark.css | grep -q 'pulsar-login-css' || \
      { echo "FATAL: the rebuilt theme resource does not carry the login colors"; exit 1; }; \
    rules="$(grep -c '{' "${w}/login.css")"; \
    [ "$(rpm -qa | sort)" = "${before}" ] || \
      { echo "FATAL: the login step changed the package set:"; diff <(echo "${before}") <(rpm -qa | sort); exit 1; }; \
    rm -rf "${w}" /tmp/pulsar-login-css; \
    echo "login screen: ${rules} of stock's login and lock rules in Pulsar's colors"

# ---------------------------------------------------------------------------
# Finalize. The initramfs carries the plymouth theme, so the dracut regen has
# to come after the overlay lands. The nvidia variant regenerates it a second
# time because it adds modprobe.d options that also live in the initramfs.
# ---------------------------------------------------------------------------
# greenboot-healthcheck.service and the others are enabled HERE, not by the
# preset file: presets only run on a fresh `bootc install`, never on a rebase,
# so on a rebased system the units would silently never start. This writes the
# /etc wants symlink, which the ostree /etc merge carries onto rebased systems.
# greenboot in particular ships NO preset entry of its own (checked against
# the F44 package), so without this line it installs and never runs.
#
# Enabling greenboot-healthcheck.service also pulls in greenboot-success.target
# and greenboot-set-rollback-trigger.service via its [Install] Also=.
#
# podman-auto-update.timer is enabled --global, i.e. for every USER session,
# not the system. Quadlets in this image's workflow are rootless by design, so
# the system timer would find nothing to update. It only touches containers
# explicitly labelled AutoUpdate= (see the shipped template), so enabling it
# by default cannot surprise a container that did not opt in.
#
# Deliberately the ONLY enablement. A second symlink under /usr/lib would
# survive `systemctl disable`, leaving a unit that reports disabled and keeps
# running. The preset files mirror this list as POLICY, not symlinks -- see
# their headers for why that does not recreate the problem -- and the
# assertion below keeps them in lockstep with the calls here.
# pulsar-update-check.timer is enabled --global, for the same reason
# podman-auto-update.timer is: it ends in a desktop notification and the
# session bus lives in the user session. It only READS -- one rpm-ostree
# status, one registry call -- and never stages or applies anything itself;
# staging is pulsar-update-auto's, or the user's through its Update button.
#
# It is here because this image cannot rely on GNOME Software for the job, and
# that is worth stating plainly since the comment this replaces claimed the
# opposite for months. GNOME Software's rpm-ostree plugin asks the daemon via
# AutomaticUpdateTrigger and reads the answer back with
# GetCachedUpdateRpmDiff. On a deployment carrying layered packages the
# daemon's container query dies on a missing ostree.manifest-digest -- the
# layering merge commit does not carry the key, only the base commit does --
# reports the transaction successful regardless, and caches nothing. The UI
# then shows no updates, indefinitely, on a system that is months stale. Any
# user who layers a single package lands in this state, so "we ship no update
# policy and let GNOME Software handle it" was not a policy, it was an outage.
#
# The fix is a comparison rpm-ostree already has both halves for, so the timer
# stays small: see cmd_update_check in cli/lib/update.sh.
#
# pulsar-gl-check.path is --global for the same notification reason. It
# watches flatpak's change marker and tells the user to restart an app that
# is running without the NVIDIA driver's GL extension (see flatpak_gl_scan in
# cli/lib/doctor.sh). On the vanilla image it wakes up, finds no nvidia module, and
# exits.
#
# pulsar-crash-watch.path is --global for the same reason. It wakes when
# systemd-coredump stores a core and, only for an account with a coding agent
# installed, offers once per program per boot to hand the crash to it (see
# crashes_notify in cli/lib/report.sh). With no agent it exits without a word.
#
# pulsar-steam-gpu-watch.service is --global because it watches the user's
# own Steam. After a resume on the NVIDIA driver, Steam's CEF GPU process can
# wait forever on a buffer release Xwayland never sends, and the window stops
# repainting; the watcher restarts that one process when it sees the stall
# (see scripts/steam-gpu-watch.sh). On the vanilla image it never starts.
#
# pulsar-gpu-fault-watch.service is --global for the same reason: it follows
# the kernel log for NVIDIA Xid lines and tells the user, in words, when a
# game's GPU work faulted, naming the game while it still runs. A game killed
# that way leaves no core dump, so pulsar-crash-watch never sees it. Only on
# the nvidia image. Reading the kernel log needs the wheel group, which
# GNOME's first-run setup gives the account it makes (an administrator).
#
# pulsar-doc-portal-watch.timer is --global because the document portal is
# per session. Once a minute it checks that the user's portal answers, and
# restarts it when its mount is gone or it has deadlocked, which hangs every
# Flatpak app handed a file (see scripts/doc-portal-watch.sh).
#
# pulsar-steam-gl-profile.service is --global for the same reason: it puts an
# NVIDIA profile in the user's Steam that turns GL vsync off for the client's
# own window (steamwebhelper) only, whose swaps otherwise block on Xwayland
# for tens of ms. Header of the unit has the numbers. Vanilla: never starts.
#
# pulsar-theme-init.service and pulsar-theme-notice.service are --global
# because theming is per account: init themes each account once on its first
# login (and leaves a customised one alone), notice tells that account what
# happened once the Shell is up. Both are gated on stamps in the account's
# state dir, so on every later login they do not even start.
# pulsar-theme-guard.service is --global too: on each login of a themed
# account it rewrites gtk.css with solid windows if the Shell failed to load
# the glass extension (one gdbus call when nothing is wrong).
#
# pulsar-welcome.service is --global for the same per-account reason. It runs
# only on a new account's first login: init writes its marker for an account
# with no earlier desktop session (see fresh_account() in the engine), in
# place of the notice, and the welcome stamps itself shown. An existing
# account that gets this in an update is never greeted.
#
# pulsar-whats-new.service is --global for the same reason, and is the
# welcome's other half: on an account's first login on a new release, one
# notification with a button that opens the welcome app's page of that
# release's notes (/usr/share/pulsar/releases.md, docs/releases.md here).
# Once per release per account; a new account gets the tour instead.
#
# pulsar-shortcuts.service is --global for the same reason: shortcuts live in
# each account's dconf. At each login it offers what the account has not been
# offered yet (Super+Space for the command menu, Super+Print for copying
# text off the screen), once each, and only on a chord nothing there already
# answers to. The one exception: Super+Space is GNOME's layout switch, and
# an account with a single layout and GNOME's own binding gives it up to the
# menu (several layouts, or a binding of the person's own, and the menu gets
# Super+/). Removing or rebinding one in Settings > Keyboard sticks.
#
# pulsar-presence.service is --global because Discord runs in the user's
# session. On Windows, Discord shows "Playing <game>" by watching the running
# programs; the Flatpak's sandbox hides them, so it never could here. This
# watches for it: Steam games by app id, others by program path, against
# Discord's own list of known games, and tells Discord through its socket,
# as a game with Rich Presence would. Only while Flatpak Discord runs: no
# scan and no network otherwise. Discord's Activity Privacy settings still
# decide who sees it. /usr/share/user-tmpfiles.d/pulsar-discord-ipc.conf
# links the same socket where host programs look for it, and
# steam-grants.sh gives Steam's and Faugus's games the folder it lives in.
#
# pulsar-update-auto.timer is a SYSTEM unit, because staging needs root. It
# runs `pulsar update --background`: the same staging `sudo pulsar update`
# does, layers carried forward, but only on AC power and an unmetered
# connection, at idle CPU weight, and never within a minute of a resume (the
# timer counts awake time; see its header). It stages and stops. The update
# check's notification then says the new build is ready and offers GNOME's
# own restart dialog, and until someone restarts, nothing has changed.
#
# pulsar-update-stage.service is not enabled; it has no [Install]. It is what
# the notification's "Update" button starts, for the user who does not want
# to wait for the background run. 50-pulsar-update.rules lets a local, active
# admin start exactly that unit without a password, which is no more than
# Fedora's stock rpm-ostree rules already allow for an upgrade.
#
# Still deliberately NOT enabled: bootc's fetch-apply-updates.timer, which
# runs `bootc upgrade --apply` and reboots on its own, and would additionally
# drop the layers on any system that has them. Staging in the background is
# the policy; applying -- the reboot -- stays the user's call. rpm-ostree-countme.timer stays at its stock
# enablement too: an anonymous population count that keeps the Fedora base
# this image rides on counted, and a fork that objects turns off one timer.
RUN [ -f /usr/lib/bootupd/grub2-static/configs.d/08_greenboot.cfg ] || \
      { echo "FATAL: greenboot no longer ships its bootupd grub fragment; without it GRUB never decrements boot_counter and automatic rollback silently never arms"; exit 1; }; \
    [ "$(git config --system --get-all credential.helper)" = libsecret ] && \
      [ -x "$(git --exec-path)/git-credential-libsecret" ] || \
      { echo "FATAL: git's default credential helper is not libsecret, or its binary is missing; HTTPS passwords would fall back to ~/.git-credentials in plain text"; exit 1; }; \
    fcerr=$(fc-cache -f 2>&1 >/dev/null | grep -iE 'Fontconfig (error|warning).*pulsar' || true); \
    [ -z "${fcerr}" ] || \
      { echo "FATAL: fontconfig rejects part of Pulsar's font config, and drops it with only this on stderr:"; echo "${fcerr}"; exit 1; }; \
    for f in "Host Grotesk" "JetBrains Mono" "Nimbus Sans"; do \
      got=$(fc-match -f '%{family[0]}' "$f"); \
      [ "$got" = "$f" ] || \
        { echo "FATAL: font '$f' does not resolve; fontconfig substitutes '$got'. Every font key in zz0-pulsar.gschema.override would silently render in the wrong face"; exit 1; }; \
    done; \
    for g in sans-serif:"Host Grotesk" sans:"Host Grotesk" monospace:"JetBrains Mono"; do \
      got=$(fc-match -f '%{family[0]}' "${g%%:*}"); \
      [ "$got" = "${g#*:}" ] || \
        { echo "FATAL: generic '${g%%:*}' resolves to '$got', not '${g#*:}'; 52-pulsar.conf is not winning its sort order against Fedora's font configs"; exit 1; }; \
    done; \
    fc-match -f '%{family[0]}' sans-serif:lang=ja | grep -q '^Noto' || \
      { echo "FATAL: non-Latin sans-serif fallback no longer reaches Noto; 52-pulsar.conf has pinned a Latin-only face ahead of the CJK chain"; exit 1; }; \
    echo "fonts: Host Grotesk / JetBrains Mono / Nimbus Sans resolve; generics bound; non-Latin fallback intact" && \
    glib-compile-schemas /usr/share/glib-2.0/schemas && \
    systemctl enable greenboot-healthcheck.service && \
    systemctl enable pulsar-flatpaks.service && \
    systemctl enable pulsar-esp-fallback.service && \
    systemctl enable pulsar-gamemode-group.service && \
    systemctl enable pulsar-steam-grants.service && \
    systemctl enable pulsar-update-auto.timer && \
    systemctl --global enable podman-auto-update.timer && \
    systemctl --global enable gamescale-reconcile.service && \
    systemctl --global enable gamescale-broker.socket && \
    systemctl --global enable pulsar-update-check.timer && \
    systemctl --global enable pulsar-gl-check.path && \
    systemctl --global enable pulsar-crash-watch.path && \
    systemctl --global enable pulsar-steam-gpu-watch.service && \
    systemctl --global enable pulsar-gpu-fault-watch.service && \
    systemctl --global enable pulsar-doc-portal-watch.timer && \
    systemctl --global enable pulsar-steam-gl-profile.service && \
    systemctl --global enable pulsar-theme-init.service && \
    systemctl --global enable pulsar-theme-notice.service && \
    systemctl --global enable pulsar-theme-guard.service && \
    systemctl --global enable pulsar-welcome.service && \
    systemctl --global enable pulsar-whats-new.service && \
    systemctl --global enable pulsar-shortcuts.service && \
    systemctl --global enable pulsar-presence.service && \
    systemctl disable NetworkManager-wait-online.service && \
    for u in greenboot-healthcheck.service pulsar-flatpaks.service \
             pulsar-gamemode-group.service pulsar-steam-grants.service pulsar-update-auto.timer; do \
      grep -qx "enable ${u}" /usr/lib/systemd/system-preset/50-pulsar.preset || \
        { echo "FATAL: ${u} is enabled here but missing from the system preset; a full preset-all would disable it"; exit 1; }; \
    done && \
    for u in podman-auto-update.timer gamescale-reconcile.service gamescale-broker.socket pulsar-update-check.timer \
             pulsar-gl-check.path pulsar-crash-watch.path pulsar-steam-gpu-watch.service pulsar-gpu-fault-watch.service pulsar-theme-init.service pulsar-theme-notice.service \
             pulsar-theme-guard.service pulsar-welcome.service pulsar-whats-new.service pulsar-shortcuts.service pulsar-steam-gl-profile.service pulsar-doc-portal-watch.timer pulsar-presence.service; do \
      grep -qx "enable ${u}" /usr/lib/systemd/user-preset/50-pulsar.preset || \
        { echo "FATAL: ${u} is enabled --global here but missing from the user preset; a full preset-all would disable it"; exit 1; }; \
    done && \
    plymouth-set-default-theme pulsar && \
    KV=$(rpm -q --qf '%{VERSION}-%{RELEASE}.%{ARCH}' kernel-core) && \
    install -d -m 0700 /var/roothome && \
    { DRACUT_NO_XATTR=1 dracut --force --no-hostonly --reproducible --add ostree \
        --kver ${KV} /usr/lib/modules/${KV}/initramfs.img >/tmp/dracut.log 2>&1 || \
      { cat /tmp/dracut.log; echo "FATAL: dracut exited nonzero"; exit 1; }; }; \
    cat /tmp/dracut.log; \
    if grep -q 'dracut\[E\]: FAILED' /tmp/dracut.log; then \
      echo "FATAL: dracut logged a module-install failure above and exited 0 anyway"; \
      exit 1; \
    fi; \
    lsinitrd /usr/lib/modules/${KV}/initramfs.img | grep -q ostree-prepare-root || \
      { echo "FATAL: initramfs is missing ostree-prepare-root; the image cannot switch root"; exit 1; }

# `--add ostree` is BOOT-CRITICAL, learned the hard way: dracut decides which
# modules to include by probing the environment it runs in, and a container
# build has no /run/ostree-booted -- so a plain `dracut` silently omits the
# ostree module. The resulting image boots the initramfs, shows plymouth, and
# then dies at switch-root with "/sysroot does not seem to be an OS tree.
# os-release file is missing", because nothing ever ran ostree-prepare-root.
# The lsinitrd assertion turns that brick into a red build. --no-hostonly for
# the same probing reason (the "host" is a build container, not the laptop),
# --reproducible because there is no reason not to.
#
# DRACUT_NO_XATTR=1 is what lets this build on an SELinux host at all, and it
# is not a workaround for a policy problem -- there is no denial and no AVC.
# podman mounts the container rootfs with a MOUNT-WIDE context=:
#
#   overlay / overlay rw,context="system_u:object_r:container_file_t:s0:c793,c938",...
#
# A filesystem mounted that way has one label for every file by definition, so
# the kernel answers setxattr("security.selinux") with EOPNOTSUPP -- Operation
# not supported, never Permission denied. dracut-init.sh then builds its copy
# command as `cp --preserve=mode,xattr,timestamps,ownership` whenever it is
# root and DRACUT_NO_XATTR is unset, cp exits 1 on the failed attribute, and
# dracut logs dracut[E]: FAILED and EXITS 0 -- caught only by the grep below.
#
# Because it is a mount option rather than an enforcement decision, SELinux
# being permissive does not help: permissive relaxes denials, and this is not
# one. Only a host with SELinux fully disabled avoids it, which is why this
# never appeared on the Ubuntu runners and appeared immediately on Rocky.
#
# Dropping the xattr costs nothing here. The labels being copied are the
# container's own mount-wide label, not the image's, and files inside an
# initramfs cpio are labelled from policy at runtime regardless. It also makes
# the initramfs identical to the one an SELinux-less builder produces, which
# is what --reproducible is for.
#
# /var/roothome exists before dracut runs because /root is an ostree symlink
# into it and the base image started shipping /var empty: dracut's base
# module installs /root, and a dangling symlink turned into
# "dracut-install: ERROR: installing '/root'" -- which dracut logs as
# dracut[E]: FAILED and then EXITS 0. That is why the log is grepped: the
# lsinitrd assertion checks one known-critical file, the grep catches every
# module-install failure dracut swallowed. Grepped for "FAILED" specifically,
# not every [E] line -- "No '/dev/log' or 'logger'" is chronic container
# noise with nothing behind it.

# /var is machine-local state; nothing the build left there (dnf caches,
# anything flatpak-shaped) belongs in the image, so clear it wholesale. Then
# put back an empty /var/tmp WITH the sticky bit: unprivileged tooling in
# derived builds (akmodsbuild in the nvidia variant) needs it writable, and
# if a later dnf run recreates it instead, it comes back root-only 0755.
RUN dnf5 clean all && \
    rm -rf /tmp/* /var/* && \
    install -d -m 1777 /var/tmp && \
    bootc container lint
