//! Trusted-local enrollment-only peering pins. No capability or runtime grants.
use super::*;
use serde_json::{Value, json};

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct EnrollmentPin {
    pub household: String,
    pub local_router: String,
    pub remote_router: String,
    pub attending: String,
}
impl EnrollmentPin {
    pub fn request(&self, outbound: bool) -> Value {
        let (sender, receiver) = if outbound {
            (&self.local_router, &self.remote_router)
        } else {
            (&self.remote_router, &self.local_router)
        };
        json!({"method":"peer.enroll","correlation_id":"eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee",
            "household":self.household,"sender":sender,"receiver":receiver,
            "attending":self.attending,"offer":{"versions":["0.1"]}})
    }
    fn validate(&self) -> Result<()> {
        crate::peering::validate_peering("peer-enroll", &self.request(true))
            .map_err(|_| AuthorityError::InvalidArgument)?;
        if self.local_router == self.remote_router
            || (self.attending != self.local_router && self.attending != self.remote_router)
        {
            return Err(AuthorityError::InvalidArgument);
        }
        Ok(())
    }
}
fn initialize(db: &Connection) -> Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS proto_enrollment_pins(local TEXT NOT NULL, remote TEXT NOT NULL, binding TEXT NOT NULL, active INTEGER NOT NULL, PRIMARY KEY(local,remote));")?;
    Ok(())
}
impl Authority {
    /// Explicit local provisioning only. A retired binding cannot be reactivated.
    pub fn pin_enrollment(&self, pin: &EnrollmentPin) -> Result<()> {
        pin.validate()?;
        let mut state = self.0.lock().map_err(|_| AuthorityError::Storage)?;
        initialize(&state.db)?;
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let binding = serde_json::to_string(pin).map_err(|_| AuthorityError::InvalidArgument)?;
        tx.execute(
            "INSERT OR IGNORE INTO proto_enrollment_pins VALUES(?1,?2,?3,1)",
            params![pin.local_router, pin.remote_router, binding],
        )?;
        let retained: (String, bool) = tx.query_row(
            "SELECT binding,active FROM proto_enrollment_pins WHERE local=?1 AND remote=?2",
            params![pin.local_router, pin.remote_router],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if retained != (binding, true) {
            return Err(AuthorityError::PermissionDenied);
        }
        tx.commit()?;
        Ok(())
    }
    pub fn verify_enrollment_pin(&self, pin: &EnrollmentPin) -> Result<()> {
        pin.validate()?;
        let state = self.0.lock().map_err(|_| AuthorityError::Storage)?;
        initialize(&state.db)?;
        let binding = serde_json::to_string(pin).map_err(|_| AuthorityError::InvalidArgument)?;
        let retained: Option<(String, bool)> = state
            .db
            .query_row(
                "SELECT binding,active FROM proto_enrollment_pins WHERE local=?1 AND remote=?2",
                params![pin.local_router, pin.remote_router],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if retained != Some((binding, true)) {
            return Err(AuthorityError::PermissionDenied);
        }
        Ok(())
    }
    pub fn revoke_enrollment_pin(&self, pin: &EnrollmentPin) -> Result<()> {
        let state = self.0.lock().map_err(|_| AuthorityError::Storage)?;
        initialize(&state.db)?;
        state.db.execute(
            "UPDATE proto_enrollment_pins SET active=0 WHERE local=?1 AND remote=?2",
            params![pin.local_router, pin.remote_router],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pins_are_exact_durable_separate_and_not_reactivated() {
        let path =
            std::env::temp_dir().join(format!("home-pin-{}.db", SecretKey::generate().public()));
        let a = Authority::open(&path).unwrap();
        let local = SecretKey::generate().public();
        let remote = SecretKey::generate().public();
        let pin = EnrollmentPin {
            household: "11".repeat(16),
            local_router: format!("hub:{local}"),
            remote_router: format!("hub:{remote}"),
            attending: format!("hub:{remote}"),
        };
        assert!(a.verify_enrollment_pin(&pin).is_err());
        a.pin_enrollment(&pin).unwrap();
        a.pin_enrollment(&pin).unwrap();
        a.verify_enrollment_pin(&pin).unwrap();
        let mut other = pin.clone();
        other.household = "22".repeat(16);
        assert!(a.verify_enrollment_pin(&other).is_err());
        assert!(a.pin_enrollment(&other).is_err());
        let state = a.0.lock().unwrap();
        let count: i64 = state
            .db
            .query_row(
                "SELECT (SELECT count(*) FROM proto_peers)+(SELECT count(*) FROM proto_grants)",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 0);
        drop(state);
        a.revoke_enrollment_pin(&pin).unwrap();
        drop(a);
        let a = Authority::open(&path).unwrap();
        assert!(a.verify_enrollment_pin(&pin).is_err());
        assert!(a.pin_enrollment(&pin).is_err());
        drop(a);
        std::fs::remove_file(path).unwrap();
    }
}
