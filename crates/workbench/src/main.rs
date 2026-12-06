fn main() {
    // `edoctsur [folder]`
    edoctsur_workbench::run(std::env::args_os().nth(1).map(std::path::PathBuf::from));
}
