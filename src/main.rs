fn main() -> std::process::ExitCode {
    let _flare = flareapp::init(
        flareapp::config!()
            .service_name("freek-dev-rust")
            .censor_client_ips(true)
            .traces_sample_rate(0.0),
    );
    match app::configure() {
        Ok(builder) => match builder.try_create() {
            Ok(application) => {
                let arguments: Vec<_> = std::env::args().skip(1).collect();
                if !app::preview::copy_preview::command_allowed(application.config(), &arguments) {
                    eprintln!("Command disabled in the read-only database copy");
                    return std::process::ExitCode::FAILURE;
                }
                if !app::services::post_images::command_allowed(application.config(), &arguments) {
                    eprintln!("OG commands require explicit capture opt-in");
                    return std::process::ExitCode::FAILURE;
                }
                if app::preview::copy_preview::validate(application.config()).is_err() {
                    eprintln!("Unsafe read-only copy configuration");
                    return std::process::ExitCode::FAILURE;
                }
                application.run()
            }
            Err(_) => {
                eprintln!("Could not configure application");
                std::process::ExitCode::FAILURE
            }
        },
        Err(error) => {
            eprintln!("Could not configure application: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}
