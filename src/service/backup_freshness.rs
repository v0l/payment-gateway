use super::*;
use crate::mailer::templates;
use crate::ops::runs;

impl Service {
    pub async fn check_backup_freshness(&self) -> Result<Option<String>> {
        let now = self.clock.now();
        let Some(stale) =
            runs::stale_backup(&self.pool, now, self.treasury.backup_max_age_hours()).await?
        else {
            return Ok(None);
        };
        self.mail_stale_backup(&stale.message).await;
        Ok(Some(stale.message))
    }

    async fn mail_stale_backup(&self, message: &str) {
        let now = self.clock.now();
        let cutoff = now - Duration::seconds(runs::STALE_ALERT_INTERVAL_SECS);
        match db::claim_notification(&self.pool, 0, runs::STALE_ALERT_KIND, now, cutoff).await {
            Ok(true) => {}
            Ok(false) => return,
            Err(e) => {
                log::warn!("backup alert throttle failed: {e:#}");
                return;
            }
        }
        log::error!("backup alert: {message}");
        if !self.mailer.enabled() {
            return;
        }
        match db::operator_emails(&self.pool).await {
            Ok(list) => {
                for to in list {
                    self.send_mail(templates::event(&to, "operator", "Backup alert", message));
                }
            }
            Err(e) => log::warn!("backup alert recipients failed: {e:#}"),
        }
    }
}
