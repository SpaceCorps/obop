//! Single-use process for one obop:ext validator. The parent supplies just the
//! integer and component bytes. No WASI, service credentials or host imports.
use std::io::{self, Read, Write};
use std::time::Duration;
use wasmtime::component::{Component, Linker};
use wasmtime::{Config, Engine, Store, StoreLimitsBuilder};

const MAX_COMPONENT: usize = 128 * 1024;

fn validate(bytes: &[u8], value: i64) -> wasmtime::Result<bool> {
    let mut config = Config::new();
    config
        .wasm_component_model(true)
        .consume_fuel(true)
        .epoch_interruption(true)
        .max_wasm_stack(256 * 1024);
    let engine = Engine::new(&config)?;
    let component = Component::from_binary(&engine, bytes)?;
    let limits = StoreLimitsBuilder::new()
        .memory_size(8 * 1024 * 1024)
        .table_elements(1024)
        .instances(8)
        .tables(2)
        .memories(1)
        .trap_on_grow_failure(true)
        .build();
    let mut store = Store::new(&engine, limits);
    store.limiter(|s| s);
    store.set_fuel(1_000_000)?;
    store.set_epoch_deadline(1);
    let timer = engine.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(250));
        timer.increment_epoch();
    });
    let instance = Linker::new(&engine).instantiate(&mut store, &component)?;
    let check = instance.get_typed_func::<(i64,), (bool,)>(&mut store, "validate")?;
    let (ok,) = check.call(&mut store, (value,))?;
    Ok(ok)
}

fn run() -> Option<()> {
    let mut input = io::stdin().lock();
    let mut value = [0; 8];
    input.read_exact(&mut value).ok()?;
    let mut bytes = vec![];
    input
        .take(MAX_COMPONENT as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > MAX_COMPONENT {
        return None;
    }
    let ok = validate(&bytes, i64::from_le_bytes(value)).ok()?;
    io::stdout().write_all(&[u8::from(ok)]).ok()
}

fn main() -> std::process::ExitCode {
    if run().is_some() {
        std::process::ExitCode::SUCCESS
    } else {
        std::process::ExitCode::FAILURE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn component(body: &str) -> Vec<u8> {
        wat::parse_str(format!(
            r#"(component
            (core module $m
                (func (export "f") (param i64) (result i32) {body}))
            (core instance $i (instantiate $m))
            (func (export "validate") (param "value" s64) (result bool)
                (canon lift (core func $i "f"))))"#
        ))
        .unwrap()
    }

    #[test]
    fn published_parcel_example_validates_a_ten_kilo_minimum() {
        use base64::{Engine as _, engine::general_purpose::STANDARD};
        let pack = include_str!("../../../../examples/extensions/parcel.toml");
        let line = pack
            .lines()
            .find(|line| line.starts_with("component = "))
            .unwrap();
        let bytes = STANDARD.decode(line.split('"').nth(1).unwrap()).unwrap();
        assert!(validate(&bytes, 12).unwrap());
        assert!(validate(&bytes, 10).unwrap());
        assert!(!validate(&bytes, 9).unwrap());
        // A truncated component still passes the package header check.
        // Only a valid, executable component can return a verdict.
        assert!(validate(&bytes[..bytes.len() - 1], 12).is_err());
    }

    #[test]
    fn checked_component_sees_only_one_integer() {
        let c = component("local.get 0 i64.const 10 i64.ge_s");
        assert!(validate(&c, 11).unwrap());
        assert!(!validate(&c, -11).unwrap());
    }

    #[test]
    fn traps_runaway_code_and_refuses_imports_and_large_memories() {
        for c in [
            component("loop br 0 end unreachable"),
            component("unreachable"),
            wat::parse_str(r#"(component (import "http" (func)))"#).unwrap(),
            wat::parse_str(
                r#"(component (core module $m (memory 129))
                (core instance (instantiate $m)))"#,
            )
            .unwrap(),
            vec![],
        ] {
            assert!(validate(&c, 1).is_err());
        }
    }
}
