//! pulsar agent model: a local model server, for an agent with no cloud
//! account. llama.cpp's own server image as a rootless podman quadlet, an
//! OpenAI-compatible API on 127.0.0.1 only, the image matching the
//! hardware (CUDA on the nvidia image, Vulkan where there is a /dev/dri,
//! plain CPU otherwise); not started at login unless asked. opencode gets
//! a "Local (Pulsar)" provider beside its others; aider gets the line to
//! run. (Port of cli/lib/model.sh.)

use crate::common::{self, die, errexit, exit, out};
use crate::run;
use std::process::Command;

const UNIT: &str = "pulsar-model";

struct Paths {
    unit_dir: String,
    model_dir: String,
    port: String,
    default: String,
    key: String,
}

fn paths() -> Paths {
    let home = common::home();
    let cfg = {
        let x = common::env_str("XDG_CONFIG_HOME");
        if x.is_empty() { format!("{home}/.config") } else { x }
    };
    let data = {
        let x = common::env_str("XDG_DATA_HOME");
        if x.is_empty() { format!("{home}/.local/share") } else { x }
    };
    Paths {
        unit_dir: common::env_or("PULSAR_QUADLET_DIR", &format!("{cfg}/containers/systemd")),
        model_dir: common::env_or("PULSAR_MODEL_DIR", &format!("{data}/pulsar/models")),
        port: common::env_or("PULSAR_MODEL_PORT", "8080"),
        default: common::env_or("PULSAR_MODEL_DEFAULT", "bartowski/Qwen2.5-Coder-7B-Instruct-GGUF"),
        // The server's key: with one, no web page in the browser can use
        // the model on 127.0.0.1, and CORS names only the server itself.
        key: common::env_or("PULSAR_MODEL_KEY", &format!("{cfg}/pulsar/model-key")),
    }
}

fn config_home() -> String {
    let x = common::env_str("XDG_CONFIG_HOME");
    if x.is_empty() { format!("{}/.config", common::home()) } else { x }
}

/// The key, made (0600, 64 hex digits) when there's none.
fn model_key(p: &Paths) -> String {
    if !common::nonempty(&p.key) {
        errexit(run::status(Command::new("mkdir").args(["-p", &common::dirname(&p.key)])));
        let hex = common::random_hex(32);
        common::write_redirect(&p.key, hex.as_bytes(), Some(0o077));
    }
    match std::fs::read(&p.key) {
        Ok(b) => String::from_utf8_lossy(&b).into_owned(),
        Err(e) => {
            eprintln!("cat: {}: {}", p.key, common::strerror(&e));
            exit(1)
        }
    }
}

/// cuda | vulkan | cpu, for this machine
fn model_backend() -> &'static str {
    if common::mf("variant").contains("nvidia") {
        return "cuda";
    }
    if common::exists(&common::env_or("PULSAR_DRI", "/dev/dri")) {
        "vulkan"
    } else {
        "cpu"
    }
}

fn model_quadlet(p: &Paths, model: &str, backend: &str, at_login: bool) -> String {
    let (image, device) = match backend {
        "cuda" => ("ghcr.io/ggml-org/llama.cpp:server-cuda", "AddDevice=nvidia.com/gpu=all"),
        "vulkan" => ("ghcr.io/ggml-org/llama.cpp:server-vulkan", "AddDevice=/dev/dri"),
        _ => ("ghcr.io/ggml-org/llama.cpp:server", ""),
    };
    let port = &p.port;
    let mut s = format!(
        "# Written by `pulsar agent model on`; `pulsar agent model off` removes it.
# llama.cpp's server on 127.0.0.1:{port} (OpenAI-compatible), {backend}.
[Unit]
Description=Local model server for coding agents ({model})
After=network-online.target

[Container]
Image={image}
{device}
PublishPort=127.0.0.1:{port}:8080
Volume={dir}:/models:Z
Volume={key}:/run/model-key:ro,Z
Environment=LLAMA_CACHE=/models
# --jinja: the model's own chat template, which is what makes tool calls work.
# The key, and CORS for the server's own origin only: see MODEL_KEY.
Exec=--host 0.0.0.0 --port 8080 -hf {model} --jinja -ngl 999 -c 32768 --api-key-file /run/model-key --cors-origins http://127.0.0.1:{port}
AutoUpdate=registry

[Service]
# the first start pulls the image and downloads the model
TimeoutStartSec=1800
Restart=on-failure
",
        dir = p.model_dir,
        key = p.key,
    );
    if at_login {
        s.push_str("\n[Install]\nWantedBy=default.target\n");
    }
    s
}

/// The provider opencode shows as "Local (Pulsar)", next to its others;
/// `remove` takes it back. Nothing when opencode has no config folder.
fn model_opencode(p: &Paths, add: bool, model: &str) {
    let f = format!("{}/opencode/opencode.json", config_home());
    if !common::is_dir(&common::dirname(&f)) || !common::have("jq") {
        return;
    }
    if !common::nonempty(&f) {
        common::write_redirect(&f, b"{}\n", None);
    }
    if run::status(common::silent(Command::new("jq").args(["-e", ".", &f]))) != 0 {
        out(&format!("{f} is not JSON; add the local provider yourself\n"));
        return;
    }
    let (st, tmp) = run::subst(Command::new("mktemp").arg(format!("{f}.XXXXXX")), None, false);
    errexit(st);
    let tmpf = match std::fs::OpenOptions::new().write(true).truncate(true).create(true).open(&tmp) {
        Ok(x) => x,
        Err(e) => {
            eprintln!("pulsar: {tmp}: {}", common::strerror(&e));
            exit(1)
        }
    };
    let mut jq = Command::new("jq");
    if add {
        let id = common::basename(model);
        // the key from its file, not on jq's command line
        model_key(p);
        jq.args([
            "--arg", "url", &format!("http://127.0.0.1:{}/v1", p.port), "--arg", "id", &id, "--rawfile", "key", &p.key,
            ".provider[\"pulsar-local\"] = {npm: \"@ai-sdk/openai-compatible\", name: \"Local (Pulsar)\",\n               options: {baseURL: $url, apiKey: ($key | rtrimstr(\"\\n\"))}, models: {($id): {name: $id, tool_call: true}}}",
            &f,
        ]);
    } else {
        jq.args(["del(.provider[\"pulsar-local\"]) | if .provider == {} then del(.provider) else . end", &f]);
    }
    jq.stdout(tmpf);
    errexit(run::status(&mut jq));
    if add {
        out("opencode: added the \"Local (Pulsar)\" provider (pick it with /models)\n");
    }
    // it holds the model's key: the user's alone
    errexit(run::status(Command::new("chmod").args([&format!("--reference={f}"), &tmp])));
    errexit(run::status(Command::new("chmod").args(["go=", &tmp])));
    errexit(run::status(Command::new("mv").args([&tmp, &f])));
}

fn aider_line(p: &Paths, model: &str) -> String {
    let name = model.split(':').next().unwrap_or("");
    let base = run::subst(Command::new("basename").arg(name), None, false).1;
    format!(
        "aider    aider --openai-api-base http://127.0.0.1:{}/v1 --openai-api-key \"$(cat {})\" --model openai/{}\n",
        p.port, p.key, base
    )
}

pub fn agent_model(args: &[String]) -> ! {
    let sub = args.first().cloned().unwrap_or_default();
    let mut rest = args.iter().skip(1);
    let (mut model, mut at_login, mut purge) = (String::new(), false, false);
    while let Some(a) = rest.next() {
        match a.as_str() {
            "--model" => match rest.next() {
                Some(v) => model = v.clone(),
                None => die("--model wants a Hugging Face repo[:quant]"),
            },
            x if x.starts_with("--model=") => model = x["--model=".len()..].to_string(),
            "--at-login" => at_login = true,
            "--purge" => purge = true,
            x => die(&format!("unknown option: {x} (see: pulsar agent --help)")),
        }
    }
    let p = paths();
    let unit = format!("{}/{UNIT}.container", p.unit_dir);
    match sub.as_str() {
        "" | "status" => {
            if !common::is_file(&unit) {
                out("model    off  (pulsar agent model on [--model <hf-repo[:quant]>])\n");
                exit(0);
            }
            let state = run::subst(
                Command::new("systemctl").args(["--user", "is-active", &format!("{UNIT}.service")]),
                None,
                true,
            )
            .1;
            let text = match std::fs::read(&unit) {
                Ok(b) => String::from_utf8_lossy(&b).into_owned(),
                Err(e) => {
                    eprintln!("sed: can't read {unit}: {}", common::strerror(&e));
                    exit(2)
                }
            };
            let m: Vec<String> = text.lines().filter_map(exec_model).collect();
            let m = run::subst_text(m.join("\n").as_bytes());
            out(&format!("model    {}  {m}\n", if state.is_empty() { "inactive" } else { &state }));
            out(&format!("endpoint http://127.0.0.1:{}/v1  (OpenAI-compatible)\n", p.port));
            out(&format!("key      {}  (every request needs it)\n", p.key));
            out(&aider_line(&p, &m));
        }
        "on" => {
            common::need("podman");
            if model.is_empty() {
                model = p.default.clone();
            }
            if !model.contains('/') {
                die(&format!("--model wants a Hugging Face repo, owner/name[:quant] (got: {model})"));
            }
            if model.chars().any(|c| !(c.is_ascii_alphanumeric() || "._:/-".contains(c))) {
                die(&format!("not a model reference: {model}"));
            }
            let backend = model_backend();
            errexit(run::status(Command::new("mkdir").args(["-p", &p.unit_dir, &p.model_dir])));
            model_key(&p);
            common::write_redirect(&unit, model_quadlet(&p, &model, backend, at_login).as_bytes(), None);
            errexit(run::status(Command::new("systemctl").args(["--user", "daemon-reload"])));
            out(&format!("starting {model} ({backend}); the first start downloads the image and the model\n"));
            if run::status(Command::new("systemctl").args(["--user", "restart", &format!("{UNIT}.service")])) != 0 {
                die(&format!("the model server did not start: journalctl --user -u {UNIT}"));
            }
            model_opencode(&p, true, &model);
            out(&format!("endpoint http://127.0.0.1:{}/v1  (OpenAI-compatible)\n", p.port));
            out(&format!("key      {}  (every request needs it)\n", p.key));
            out(&aider_line(&p, &model));
            if !at_login {
                out("to start it at each login: pulsar agent model on --at-login\n");
            }
        }
        "off" => {
            if common::is_file(&unit) {
                run::status_quiet(Command::new("systemctl").args(["--user", "stop", &format!("{UNIT}.service")]));
                errexit(run::status(Command::new("rm").args(["-f", &unit])));
                errexit(run::status(Command::new("systemctl").args(["--user", "daemon-reload"])));
                out("stopped and removed the local model server\n");
            } else {
                out("the local model server is not set up\n");
            }
            model_opencode(&p, false, "");
            if purge {
                if !common::rm_tree(&p.model_dir, &common::dirname(&p.model_dir)) {
                    die(&format!("could not delete {}", p.model_dir));
                }
                out(&format!("deleted the downloaded models in {}\n", p.model_dir));
            } else if common::is_dir(&p.model_dir) {
                let (_, o) = run::capture(Command::new("du").args(["-sh", &p.model_dir]), None, true);
                let size: Vec<&str> = std::str::from_utf8(&o).unwrap_or("").lines().map(|l| l.split('\t').next().unwrap_or("")).collect();
                out(&format!(
                    "the downloaded models stay in {} ({}); --purge deletes them\n",
                    p.model_dir,
                    run::subst_text(size.join("\n").as_bytes())
                ));
            }
        }
        _ => die(&format!("unknown model command: {sub} (see: pulsar agent --help)")),
    }
    exit(0)
}

/// `sed -n 's/^Exec=.* -hf \([^ ]*\) .*/\1/p'` on one line: the model the
/// unit runs (the last ` -hf <word> ` on an Exec= line).
fn exec_model(l: &str) -> Option<String> {
    let rest = l.strip_prefix("Exec=")?;
    let mut best = None;
    let mut from = 0;
    while let Some(i) = rest[from..].find(" -hf ") {
        let at = from + i;
        let after = &rest[at + 5..];
        let word_end = after.find(' ');
        if let Some(we) = word_end {
            best = Some(after[..we].to_string());
        }
        from = at + 1;
    }
    best
}
