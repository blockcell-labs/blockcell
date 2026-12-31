#[cfg(not(feature = "compact-tokenizer"))]
fn main() {}

#[cfg(feature = "compact-tokenizer")]
fn main() -> anyhow::Result<()> {
    use flate2::{write::ZlibEncoder, Compression};
    use std::{env, fs, io::Write, path::PathBuf};

    println!("cargo:rerun-if-changed=build.rs");
    let tokenizer = tiktoken_rs::cl100k_base()?;
    let mut packed = ZlibEncoder::new(Vec::new(), Compression::best());
    for token in tokenizer._decode_native_and_split((0..100_256).collect()) {
        packed.write_all(&[u8::try_from(token.len())?])?;
        packed.write_all(&token)?;
    }
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::write(out.join("cl100k.zlib"), packed.finish()?)?;
    Ok(())
}
