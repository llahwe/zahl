fn main() -> Result<(), Box<dyn std::error::Error>> {
    let proto_root = std::path::PathBuf::from("../../proto");
    let protos = [
        proto_root.join("zahl/v1/common.proto"),
        proto_root.join("zahl/v1/bank.proto"),
        proto_root.join("zahl/v1/society.proto"),
        proto_root.join("zahl/v1/market.proto"),
        proto_root.join("zahl/v1/court.proto"),
        proto_root.join("zahl/v1/ipc.proto"),
    ];
    for p in &protos {
        println!("cargo:rerun-if-changed={}", p.display());
    }
    let mut config = prost_build::Config::new();
    config.compile_protos(&protos, &[proto_root])?;
    Ok(())
}
