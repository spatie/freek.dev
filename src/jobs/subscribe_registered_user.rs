use laravel::{
    container::Inject,
    queue::{Queueable, job},
};
use spatie_mailcoach_sdk::{CreateSubscriber, Mailcoach};

use crate::{config::services::NewsletterConfig, models::User};

#[derive(Queueable)]
pub struct SubscribeRegisteredUser {
    pub(crate) user_id: i64,
}

#[job(name = "freek_dev::registration::SubscribeRegisteredUser", tries = 3, backoff = [1.minutes(), 10.minutes()])]
impl SubscribeRegisteredUser {
    async fn handle(self, client: Inject<Mailcoach>) -> laravel::Result<()> {
        crate::preview::copy_preview::require_writable()?;
        let Some(user) = User::query().find(self.user_id).await? else {
            return Ok(());
        };
        let config = laravel::config();
        let list = &config.section::<NewsletterConfig>().email_list_uuid;
        client
            .create_subscriber(list, &CreateSubscriber::new(user.email))
            .await
            .map_err(|error| laravel::Error::new(502, error))?;
        Ok(())
    }
}
