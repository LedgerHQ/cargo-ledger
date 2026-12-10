//! How an app is built for a device: with the built-in Rust triple of the
//! device's CPU, plus the settings that the custom target specs used to
//! carry.
//!
//! The settings go to `build.rustflags` through `--config`. Cargo merges
//! arrays across config sources, so they are added to the app's own
//! `[build] rustflags`. Per-device flags of the app, which the triple cannot
//! select, come from `[package.metadata.ledger.<device>] rustflags`. A
//! `[target.<triple>]` or `[target.'cfg(..)']` rustflags section, or
//! `RUSTFLAGS`, would replace these flags: the SDK's build script then fails,
//! as the `ledger_device` cfg is missing.

use cargo_metadata::camino::{Utf8Path, Utf8PathBuf};
use serde_json::Value;

use crate::Device;

impl Device {
    /// Built-in Rust triple matching the device's CPU.
    pub fn builtin_triple(self) -> &'static str {
        match self {
            Device::Nanox => "thumbv6m-none-eabi",
            Device::Nanosplus
            | Device::Stax
            | Device::Flex
            | Device::ApexP
            | Device::Apollo => "thumbv8m.main-none-eabi",
        }
    }

    /// Value of Speculos' `--model`.
    pub fn speculos_model(self) -> &'static str {
        match self {
            Device::Nanox => "nanox",
            Device::Nanosplus => "nanosp",
            Device::Stax => "stax",
            Device::Flex => "flex",
            Device::ApexP => "apex_p",
            Device::Apollo => "apollo",
        }
    }
}

/// Where and how to build an app for a device.
pub struct BuildTarget {
    /// Value of `--target`.
    pub target: String,
    /// Extra cargo arguments (`--target-dir`, `--config`).
    pub cargo_args: Vec<String>,
    /// Directory where the ELF is expected by the rest of the tooling
    /// (`<target-dir>/<device>/release`).
    pub release_dir: Utf8PathBuf,
    /// Default `cargo test` runner: Speculos for the device, or the
    /// `runner` of `[package.metadata.ledger.<device>]`.
    pub runner: String,
}

impl BuildTarget {
    /// `metadata` is the `package.metadata` value of the app.
    pub fn new(
        device: Device,
        metadata: &Value,
        target_dir: &Utf8Path,
    ) -> Self {
        let ledger = &metadata["ledger"];
        let per_device = &ledger[device.as_ref()];

        // Settings of the custom target spec that the triple lacks.
        let mut rustflags: Vec<String> = [
            "-Crelocation-model=ropi-rwpi",
            "-Clinker=link_wrap.sh",
            &format!("-Clink-arg=-T{device}_layout.ld"),
            "-Clink-arg=-Tlink.ld",
            "-Clink-arg=--wrap=__stack_chk_fail",
            "-Clink-arg=--wrap=__stack_chk_init",
            &format!("--cfg=ledger_device=\"{device}\""),
        ]
        .map(String::from)
        .into();
        if let Some(flags) = per_device["rustflags"].as_array() {
            rustflags.extend(
                flags.iter().filter_map(|f| f.as_str().map(String::from)),
            );
        }
        let rustflags = rustflags
            .iter()
            .map(|f| toml_string(f))
            .collect::<Vec<_>>()
            .join(", ");

        let runner = per_device["runner"]
            .as_str()
            .map(String::from)
            .unwrap_or_else(|| {
                format!(
                    "speculos --model {} --display headless",
                    device.speculos_model()
                )
            });

        // Devices sharing a triple would overwrite each other's artifacts
        // in a shared target directory.
        BuildTarget {
            target: device.builtin_triple().to_string(),
            cargo_args: vec![
                format!(
                    "--target-dir={}",
                    target_dir.join("builtin").join(device.as_ref())
                ),
                "--config".to_string(),
                format!("build.rustflags = [{rustflags}]"),
            ],
            release_dir: target_dir.join(device.as_ref()).join("release"),
            runner,
        }
    }

    /// `--config` arguments setting the runner of `cargo test` and
    /// `cargo run`.
    ///
    /// The triple is not quoted: Cargo ignores `target."<triple>".runner`
    /// given with `--config`, and the test binary would then be run without
    /// Speculos.
    pub fn runner_args(&self) -> [String; 2] {
        [
            "--config".to_string(),
            format!(
                "target.{}.runner = {}",
                self.target,
                toml_string(&self.runner)
            ),
        ]
    }
}

/// Warning for an app that still asks for the custom target specs, which
/// are no longer supported.
pub fn custom_target_warning(metadata: &Value) -> Option<&'static str> {
    (metadata["ledger"]["builtin_target"].as_bool() == Some(false)).then_some(
        "`builtin_target = false` is ignored: custom target specs are no \
         longer supported, apps are always built with the built-in Rust \
         triples. Remove `builtin_target` from [package.metadata.ledger].",
    )
}

/// `s` as a TOML basic string.
fn toml_string(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build(device: Device, metadata: Value) -> BuildTarget {
        BuildTarget::new(device, &metadata, Utf8Path::new("/app/target"))
    }

    #[test]
    fn builtin_target_without_metadata() {
        let t = build(Device::Stax, Value::Null);
        assert_eq!(t.target, "thumbv8m.main-none-eabi");
        assert_eq!(t.cargo_args[0], "--target-dir=/app/target/builtin/stax");
        assert!(t.cargo_args[2].contains(r#"--cfg=ledger_device=\"stax\""#));
        assert_eq!(t.release_dir, "/app/target/stax/release");
        assert_eq!(t.runner, "speculos --model stax --display headless");
    }

    #[test]
    fn builtin_target_with_device_flags() {
        let t = build(
            Device::Nanox,
            serde_json::json!({ "ledger": {
                "builtin_target": true,
                "nanox": { "rustflags": ["-Copt-level=s"] },
                "stax": { "rustflags": ["-Cfoo"] },
            }}),
        );
        assert_eq!(t.target, "thumbv6m-none-eabi");
        assert_eq!(t.cargo_args[0], "--target-dir=/app/target/builtin/nanox");
        assert_eq!(t.cargo_args[1], "--config");
        assert_eq!(
            t.cargo_args[2],
            "build.rustflags = [\"-Crelocation-model=ropi-rwpi\", \
             \"-Clinker=link_wrap.sh\", \"-Clink-arg=-Tnanox_layout.ld\", \
             \"-Clink-arg=-Tlink.ld\", \"-Clink-arg=--wrap=__stack_chk_fail\", \
             \"-Clink-arg=--wrap=__stack_chk_init\", \
             \"--cfg=ledger_device=\\\"nanox\\\"\", \"-Copt-level=s\"]"
        );
        assert_eq!(t.release_dir, "/app/target/nanox/release");
    }

    #[test]
    fn shared_triple() {
        let t = build(
            Device::ApexP,
            serde_json::json!({ "ledger": { "builtin_target": true } }),
        );
        assert_eq!(t.target, "thumbv8m.main-none-eabi");
        assert_eq!(t.cargo_args[0], "--target-dir=/app/target/builtin/apex_p");
        assert!(t.cargo_args[2].contains("-Tapex_p_layout.ld"));
    }

    #[test]
    fn apollo() {
        let t = build(Device::Apollo, Value::Null);
        assert_eq!(t.target, "thumbv8m.main-none-eabi");
        assert_eq!(t.cargo_args[0], "--target-dir=/app/target/builtin/apollo");
        assert!(t.cargo_args[2].contains("-Tapollo_layout.ld"));
        assert!(t.cargo_args[2].contains(r#"--cfg=ledger_device=\"apollo\""#));
        assert_eq!(t.release_dir, "/app/target/apollo/release");
        assert_eq!(t.runner, "speculos --model apollo --display headless");
    }

    #[test]
    fn runner() {
        let t = build(Device::Nanosplus, Value::Null);
        assert_eq!(
            t.runner_args(),
            [
                "--config",
                r#"target.thumbv8m.main-none-eabi.runner = "speculos --model nanosp --display headless""#
            ]
        );
        let t = build(
            Device::Nanox,
            serde_json::json!({ "ledger": {
                "nanox": { "runner": "speculos -m nanox --api-port 5001" },
            }}),
        );
        assert_eq!(t.runner, "speculos -m nanox --api-port 5001");
    }

    #[test]
    fn custom_target_is_ignored() {
        let warns = |m: Value| custom_target_warning(&m).is_some();
        assert!(warns(
            serde_json::json!({ "ledger": { "builtin_target": false } })
        ));
        assert!(!warns(
            serde_json::json!({ "ledger": { "builtin_target": true } })
        ));
        assert!(!warns(serde_json::json!({ "ledger": {} })));
        assert!(!warns(Value::Null));
        let t = build(
            Device::Flex,
            serde_json::json!({ "ledger": { "builtin_target": false } }),
        );
        assert_eq!(t.target, "thumbv8m.main-none-eabi");
    }
}
