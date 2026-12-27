// Compiles ../../../proto (the API shared with the Go server) without protoc: protox parses the files,
// tonic-prost-build generates the client. Only clients: the server is Go.
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../proto");
    println!("cargo:rerun-if-changed={}", root.display());
    let files: Vec<_> = std::fs::read_dir(root.join("hvatit/v1"))?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "proto"))
        .map(|p| p.strip_prefix(&root).unwrap().to_path_buf())
        .collect();
    for f in &files {
        println!("cargo:rerun-if-changed={}", root.join(f).display());
    }
    let fds = protox::compile(&files, [&root])?;
    tonic_prost_build::configure()
        .build_server(false)
        .build_transport(false)
        .bytes(".hvatit.v1")
        .compile_fds(fds)?;
    Ok(())
}
