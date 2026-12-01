use laravel::{console::Console, container::Inject};
use spatie_mailcoach_sdk::Mailcoach;

use crate::services::newsletter_draft::create_campaign;

#[laravel::console::command("newsletter:generate")]
pub async fn generate(console: &mut Console, client: Inject<Mailcoach>) -> laravel::Result<()> {
    let result = create_campaign(&client).await?;
    console.info(format!(
        "freek.dev newsletter #{} has been created with posts from {} until {}!",
        result.edition, result.start, result.end
    ));
    console.info(format!("Mailcoach URL: {}", result.url));
    Ok(())
}
