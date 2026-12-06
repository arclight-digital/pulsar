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
    let cfg = common::config_home();
    let data = common::xdg_home("DATA", ".local/share");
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

/// The key, made (0600, 64 hex digits) when there's none.
fn model_key(p: &Paths) -> String {
    if !common::nonempty(&p.key) {
        if let Some(d) = std::path::Path::new(&p.key).parent() {
            if let Err(e) = std::fs::create_dir_all(d) {
                die(&format!("{}: {e}", d.display()));
            }
        }
        let hex = common::random_hex(32);
        common::write_redirect(&p.key, hex.as_bytes(), Some(0o077));
    }
    match std::fs::read(&p.key) {
        Ok(b) => String::from_utf8_lossy(&b).into_owned(),
        Err(e) => {
            eprintln!("cat: {}: {}", p.key, e);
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
    let f = format!("{}/opencode/opencode.json", common::config_home());
    if !std::path::Path::new(&f).parent().is_some_and(|d| d.is_dir()) {
        return;
    }
    if !common::nonempty(&f) {
        common::write_redirect(&f, b"{}\n", None);
    }
    if !crate::jv::file_holds(&f) {
        out(&format!("{f} is not JSON; add the local provider yourself\n"));
        return;
    }
    let (st, tmp) = run::text(Command::new("mktemp").arg(format!("{f}.XXXXXX")), None, false);
    errexit(st);
    use crate::jv::{self, json, Value};
    let mut text = String::new();
    let id = std::path::Path::new(model).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let key = if add {
        // the key from its file
        model_key(p);
        match std::fs::read(&p.key) {
            Ok(k) => {
                let k = String::from_utf8_lossy(&k).into_owned();
                k.strip_suffix('\n').unwrap_or(&k).to_string()
            }
            Err(e) => {
                eprintln!("pulsar: {}: {}", p.key, e);
                exit(2)
            }
        }
    } else {
        String::new()
    };
    for mut v in jv::file_values(&f).unwrap_or_default() {
        // .provider of what has no keys, or a provider that has none, was jq's error
        let ok = match &mut v {
            Value::Object(o) => {
                let prov = o.get("provider").cloned().unwrap_or(Value::Null);
                match prov {
                    Value::Null | Value::Object(_) if add => {
                        let mut pm = match prov {
                            Value::Object(m) => m,
                            _ => jv::Map::new(),
                        };
                        pm.insert(
                            "pulsar-local".into(),
                            json!({"npm": "@ai-sdk/openai-compatible", "name": "Local (Pulsar)",
                                   "options": {"baseURL": format!("http://127.0.0.1:{}/v1", p.port), "apiKey": key},
                                   "models": {id.as_str(): {"name": id, "tool_call": true}}}),
                        );
                        o.insert("provider".into(), Value::Object(pm));
                        true
                    }
                    Value::Object(mut pm) => {
                        pm.shift_remove("pulsar-local");
                        if pm.is_empty() {
                            o.shift_remove("provider");
                        } else {
                            o.insert("provider".into(), Value::Object(pm));
                        }
                        true
                    }
                    Value::Null => true,
                    _ => false,
                }
            }
            Value::Null if add => {
                v = json!({"provider": {"pulsar-local": {"npm": "@ai-sdk/openai-compatible", "name": "Local (Pulsar)",
                    "options": {"baseURL": format!("http://127.0.0.1:{}/v1", p.port), "apiKey": key},
                    "models": {id.as_str(): {"name": id, "tool_call": true}}}}});
                true
            }
            Value::Null => true,
            _ => false,
        };
        if !ok {
            eprintln!("pulsar: {f}: its provider is not an object");
            exit(5)
        }
        text.push_str(&jv::pretty(&v));
        text.push('\n');
    }
    if let Err(e) = std::fs::write(&tmp, text) {
        eprintln!("pulsar: {tmp}: {}", e);
        exit(1)
    }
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
    let base = std::path::Path::new(name).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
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
            let state = run::text(
                Command::new("systemctl").args(["--user", "is-active", &format!("{UNIT}.service")]),
                None,
                true,
            )
            .1;
            let text = match std::fs::read(&unit) {
                Ok(b) => String::from_utf8_lossy(&b).into_owned(),
                Err(e) => {
                    eprintln!("sed: can't read {unit}: {}", e);
                    exit(2)
                }
            };
            let m: Vec<String> = text.lines().filter_map(exec_model).collect();
            let m = run::trimmed(m.join("\n").as_bytes());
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
                if !common::remove_inside(&p.model_dir, &std::path::Path::new(&p.model_dir).parent().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default()) {
                    die(&format!("could not delete {}", p.model_dir));
                }
                out(&format!("deleted the downloaded models in {}\n", p.model_dir));
            } else if common::is_dir(&p.model_dir) {
                let (_, o) = run::capture(Command::new("du").args(["-sh", &p.model_dir]), None, true);
                let size: Vec<&str> = std::str::from_utf8(&o).unwrap_or("").lines().map(|l| l.split('\t').next().unwrap_or("")).collect();
                out(&format!(
                    "the downloaded models stay in {} ({}); --purge deletes them\n",
                    p.model_dir,
                    run::trimmed(size.join("\n").as_bytes())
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
