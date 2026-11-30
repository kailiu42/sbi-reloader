use std::{env, fs, path::PathBuf};

fn main() {
    let has_sg2042 = env::var_os("CARGO_FEATURE_SG2042").is_some();
    let has_qemu = env::var_os("CARGO_FEATURE_QEMU").is_some();
    assert!(
        has_sg2042 ^ has_qemu,
        "exactly one of features `sg2042` or `qemu` must be enabled"
    );

    let high_base = if has_sg2042 {
        "0x01800000"
    } else {
        "0x81800000"
    };

    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR not set"));
    let linker_script = format!(
        r#"OUTPUT_ARCH(riscv)
ENTRY(_start)

SECTIONS {{
    . = {high_base};
    __image_start = .;

    .text.entry : {{
        KEEP(*(.text.entry))
    }}

    .text : ALIGN(4) {{
        *(.text .text.*)
    }}

    .rodata : ALIGN(8) {{
        *(.rodata .rodata.* .srodata .srodata.*)
    }}

    .data : ALIGN(8) {{
        *(.data .data.* .sdata .sdata.*)
    }}

    . = ALIGN(8);
    __image_end = .;

    .bss (NOLOAD) : ALIGN(8) {{
        __bss_start = .;
        *(.bss .bss.* .sbss .sbss.*)
        *(COMMON)
        . = ALIGN(16);
        __stack_bottom = .;
        . += 0x10000;
        __stack_top = .;
        . = ALIGN(8);
        __bss_end = .;
    }}

    /DISCARD/ : {{
        *(.eh_frame*)
        *(.comment)
    }}
}}
"#
    );

    let ld_path = out_dir.join("linker.ld");
    fs::write(&ld_path, linker_script).expect("failed to write linker.ld");
    println!("cargo:rustc-link-arg=-T{}", ld_path.display());

    println!("cargo:rerun-if-env-changed=FALLBACK_SBI_PATH");
    let fallback_dest = out_dir.join("fallback_sbi.bin");
    match env::var_os("FALLBACK_SBI_PATH") {
        Some(path) if !path.is_empty() => {
            let src = PathBuf::from(&path);
            println!("cargo:rerun-if-changed={}", src.display());
            fs::copy(&src, &fallback_dest).unwrap_or_else(|err| {
                panic!(
                    "failed to copy FALLBACK_SBI_PATH '{}' to '{}': {err}",
                    src.display(),
                    fallback_dest.display()
                )
            });
        }
        _ => {
            fs::write(&fallback_dest, []).expect("failed to write empty fallback_sbi.bin");
        }
    }
}
