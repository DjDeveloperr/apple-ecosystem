fn main() -> Result<(), String> {
    cupertino_account::run(cupertino_account::ipc::serve())
}
