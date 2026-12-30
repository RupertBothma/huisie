use crate::config::services::Huisie;
use crate::household::{DEMO_CASES, calendar, receipts, telegram};
use laravel::{Error, Result, console::command, db};

/// Check the installed configuration. Online checks only read provider metadata.
#[command("huisie:check")]
async fn check(
    /// Also verify the three Telegram members and Google's calendar access role.
    #[arg(long)]
    online: bool,
) -> Result<()> {
    let config = laravel::config();
    let settings = config.section::<Huisie>();
    let tg = settings
        .telegram
        .as_ref()
        .filter(|tg| tg.username.is_some())
        .ok_or_else(|| Error::msg("Check Telegram credentials, username and household IDs"))?;
    if settings.calendar.is_none() {
        return Err(Error::msg("Check the calendar ID and service account file"));
    }
    if settings.deepgram.is_none() {
        return Err(Error::msg("Check the Deepgram gateway or API key"));
    }
    if settings.pi.is_none()
        || [DEMO_CASES, "pi/household.ts", "pi/system.md", "pi/node_modules/.bin/pi"]
            .iter()
            .any(|file| !config.app.base_path.join(file).is_file())
    {
        return Err(Error::msg(
            "Check Node, Pi, the model key and the installed release files",
        ));
    }
    receipts::photo_directory().map_err(|_| Error::msg("Check the private 0700 photo directory"))?;
    let designation = db::query!("SELECT fictional FROM huisie_installation WHERE id=1")
        .scalar::<i64>()
        .await?;
    if designation != Some(i64::from(settings.fictional))
        || db::query!(
            "SELECT 1 FROM household WHERE chat_id!={tg.chat_id} OR bot_id!={tg.bot_id}
             OR partner_a!={tg.a} OR partner_b!={tg.b} LIMIT 1"
        )
        .scalar::<i64>()
        .await?
        .is_some()
    {
        return Err(Error::msg("Check the database mode and installed household identities"));
    }
    println!("Configuration, release files and household database OK");
    if online {
        if !telegram::members_present(tg).await {
            return Err(Error::msg("Telegram privacy or member lookup failed"));
        }
        println!("Telegram privacy and three current members OK");
        calendar::check_writer()
            .await
            .map_err(|_| Error::msg("Google Calendar writer access could not be verified"))?;
        println!("Google Calendar writer access OK");
    }
    Ok(())
}
