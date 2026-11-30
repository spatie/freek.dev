fn main() -> std::process::ExitCode {
    match freek_dev::application() {
        Ok(application) => application.run(),
        Err(error) => {
            eprintln!("Could not configure application: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}
