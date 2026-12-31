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
    if settings.home.is_some() {
        let home = db::query!("SELECT count(*) FROM household WHERE chat_id=0 AND bot_id=0 AND partner_a=1 AND partner_b=2 AND proof_a AND proof_b AND access_epoch=1").scalar::<i64>().await?;
        if home != Some(1)
            || db::query!("SELECT count(*) FROM household").scalar::<i64>().await? != Some(1)
            || db::query!("SELECT count(*) FROM home_access").scalar::<i64>().await? != Some(2)
            || db::query!("SELECT fictional FROM huisie_installation WHERE id=1")
                .scalar::<i64>()
                .await?
                != Some(0)
        {
            return Err(Error::msg("Check private household database and identities"));
        }
        let Some(kit) = &settings.authkit else {
            return Err(Error::msg("Missing WorkOS configuration"));
        };
        let client = kit.client.client_id();
        if db::query!("SELECT 1 FROM workos_accounts WHERE client_id <> {client} LIMIT 1")
            .scalar::<i64>()
            .await?
            .is_some()
        {
            return Err(Error::msg("WorkOS client does not match this household"));
        }
        println!("Private household and WorkOS account configuration OK");
        if online {
            if let Some(tg) = settings.telegram.as_ref() {
                if !telegram::members_present(tg).await.unwrap_or(false) {
                    return Err(Error::msg("Telegram privacy or member lookup failed"));
                }
                println!("Telegram privacy and three current members OK");
            }
            if settings.calendar.is_some() {
                calendar::check_access()
                    .await
                    .map_err(|_| Error::msg("Google Calendar reader access could not be verified"))?;
                println!("Google Calendar read-only access OK");
            }
        }
        return Ok(());
    }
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
        if !telegram::members_present(tg).await.unwrap_or(false) {
            return Err(Error::msg("Telegram privacy or member lookup failed"));
        }
        println!("Telegram privacy and three current members OK");
        calendar::check_access()
            .await
            .map_err(|_| Error::msg("Google Calendar writer access could not be verified"))?;
        println!("Google Calendar writer access OK");
    }
    Ok(())
}
