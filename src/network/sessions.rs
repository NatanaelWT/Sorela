//! Consent & session state machine enforcing K01–K07 rules:
//! - Laptop monitoring defaults OFF; when ON, auto-starts at most ONE session per Sorela process launch.
//! - Stopping via UI/tray prevents auto-restart until next process launch or explicit toggle ON.
//! - Every hotspot connection gets a fresh ephemeral `connection_id`; IP/MAC/name reuse NEVER inherits consent.
//! - Hotspot off, disconnect, revoke, adapter/sleep doubt, app exit, or >5s heartbeat loss ends sessions.

#![allow(dead_code)]

use crate::network::core::{
    HEARTBEAT_TIMEOUT_SECS, HotspotClientInfo, SessionStateKind, SessionView, SourceKind,
    make_opaque_id,
};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug)]
pub struct PendingConsent {
    pub connection_id: String,
    pub display_name: String,
    pub ip: Option<String>,
    pub mac: Option<String>,
    pub opened_at: i64,
}

pub struct SessionManager {
    pub generation: u64,
    pub laptop_auto_started_this_run: bool,
    pub user_stopped_this_run: bool,
    pub last_heartbeat_ts: i64,
    pub active_sessions: HashMap<String, SessionView>,
    /// Tracks active ephemeral `connection_id` per physical MAC/key solely while continuously connected.
    connected_conn_ids: HashMap<String, (String, i64)>,
    revoked_conn_ids: HashSet<String>,
}

impl SessionManager {
    pub fn new(now: i64) -> Self {
        Self {
            generation: 1,
            laptop_auto_started_this_run: false,
            user_stopped_this_run: false,
            last_heartbeat_ts: now,
            active_sessions: HashMap::new(),
            connected_conn_ids: HashMap::new(),
            revoked_conn_ids: HashSet::new(),
        }
    }

    fn bump_gen(&mut self) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        self.generation
    }

    /// K02: Start at most one laptop session on process launch when `monitor_enabled == true`.
    pub fn maybe_auto_start_laptop(
        &mut self,
        monitor_enabled: bool,
        now: i64,
        state: SessionStateKind,
    ) -> Option<SessionView> {
        if !monitor_enabled || self.laptop_auto_started_this_run || self.user_stopped_this_run {
            return None;
        }
        if self.has_active_laptop() {
            self.laptop_auto_started_this_run = true;
            return None;
        }
        self.laptop_auto_started_this_run = true;
        Some(self.start_laptop_session(now, state, ""))
    }

    pub fn has_active_laptop(&self) -> bool {
        self.active_sessions.values().any(|s| {
            s.source_kind == SourceKind::Laptop
                && matches!(
                    s.state,
                    SessionStateKind::Preparing
                        | SessionStateKind::Recording
                        | SessionStateKind::Limited
                )
        })
    }

    pub fn start_laptop_session(
        &mut self,
        now: i64,
        state: SessionStateKind,
        reason: &str,
    ) -> SessionView {
        if let Some(existing) = self
            .active_sessions
            .values()
            .find(|s| s.source_kind == SourceKind::Laptop)
        {
            return existing.clone();
        }
        self.user_stopped_this_run = false;
        self.bump_gen();
        let ses = SessionView {
            session_id: make_opaque_id("S"),
            source_kind: SourceKind::Laptop,
            connection_id: make_opaque_id("conn-laptop"),
            display_label: "Laptop".into(),
            ip: None,
            mac: None,
            started_at: now,
            ended_at: None,
            state,
            stop_reason: reason.into(),
            quality: if state == SessionStateKind::Limited {
                "limited".into()
            } else {
                "ok".into()
            },
            read_revoked: false,
            rx_bytes: (state != SessionStateKind::Limited).then_some(0),
            tx_bytes: (state != SessionStateKind::Limited).then_some(0),
            pkts_captured: 0,
            pkts_dropped: 0,
            pkts_truncated: 0,
            packet_status: if state == SessionStateKind::Limited {
                "tidak direkam"
            } else {
                "aktif"
            }
            .into(),
            retention_until: None,
        };
        self.active_sessions
            .insert(ses.session_id.clone(), ses.clone());
        ses
    }

    /// Reconcile live hotspot client observations; assigns NEW `connection_id` on every reconnect!
    pub fn reconcile_hotspot_clients(
        &mut self,
        hotspot_on: bool,
        observed: &[(String, Option<String>, Option<String>)], // (name, ip, mac)
        now: i64,
    ) -> (Vec<HotspotClientInfo>, Vec<SessionView>) {
        let mut ended = Vec::new();
        if !hotspot_on {
            self.connected_conn_ids.clear();
            let ids: Vec<String> = self
                .active_sessions
                .iter()
                .filter(|(_, s)| s.source_kind == SourceKind::HotspotClient)
                .map(|(k, _)| k.clone())
                .collect();
            for id in ids {
                if let Some(mut s) = self.active_sessions.remove(&id) {
                    s.ended_at = Some(now);
                    s.state = SessionStateKind::Stopped;
                    s.stop_reason = "hotspot_off".into();
                    ended.push(s);
                }
            }
            if !ended.is_empty() {
                self.bump_gen();
            }
            return (Vec::new(), ended);
        }

        let mut present_keys = HashSet::new();
        let mut next_clients = Vec::with_capacity(observed.len());
        for (name, ip, mac) in observed {
            // Track presence by MAC (fallback name+ip), never exposing raw continuity as consent inheritance
            let key = mac
                .as_deref()
                .filter(|m| !m.is_empty())
                .map(|m| m.to_ascii_lowercase())
                .unwrap_or_else(|| {
                    format!(
                        "{}|{}",
                        name.trim().to_ascii_lowercase(),
                        ip.as_deref().unwrap_or("")
                    )
                });
            present_keys.insert(key.clone());
            let (cid, since) = self
                .connected_conn_ids
                .entry(key)
                .or_insert_with(|| (make_opaque_id("conn-hs"), now))
                .clone();
            let active_sid = self
                .active_sessions
                .values()
                .find(|s| s.connection_id == cid)
                .map(|s| s.session_id.clone());
            next_clients.push(HotspotClientInfo {
                connection_id: cid,
                display_name: name.clone(),
                ip: ip.clone(),
                mac: mac.clone(),
                connected_since: since,
                rx_bytes: None,
                tx_bytes: None,
                authorized: active_sid.is_some(),
                needs_reconfirm: false,
                active_session_id: active_sid,
            });
        }

        // Remove disconnected clients so reconnecting creates a brand-new connection_id (K05)!
        let gone_keys: Vec<String> = self
            .connected_conn_ids
            .keys()
            .filter(|k| !present_keys.contains(*k))
            .cloned()
            .collect();
        let mut gone_cids = HashSet::new();
        for k in gone_keys {
            if let Some((cid, _)) = self.connected_conn_ids.remove(&k) {
                gone_cids.insert(cid);
            }
        }
        let drop_sids: Vec<String> = self
            .active_sessions
            .iter()
            .filter(|(_, s)| {
                s.source_kind == SourceKind::HotspotClient && gone_cids.contains(&s.connection_id)
            })
            .map(|(k, _)| k.clone())
            .collect();
        for sid in drop_sids {
            if let Some(mut s) = self.active_sessions.remove(&sid) {
                s.ended_at = Some(now);
                s.state = SessionStateKind::Stopped;
                s.stop_reason = "disconnected".into();
                ended.push(s);
            }
        }
        if !ended.is_empty() {
            self.bump_gen();
        }
        (next_clients, ended)
    }

    /// K04/K05: Grant manual consent bound strictly to the current ephemeral `connection_id`.
    pub fn grant_client_consent(
        &mut self,
        pending: &PendingConsent,
        current_clients: &[HotspotClientInfo],
        now: i64,
        state: SessionStateKind,
    ) -> Result<SessionView, String> {
        // Re-verify identity at confirmation click time!
        let still_here = current_clients
            .iter()
            .find(|c| {
                c.connection_id == pending.connection_id
                    && c.mac == pending.mac
                    && c.ip == pending.ip
            })
            .ok_or_else(|| {
                "Perangkat berubah atau terputus saat dialog terbuka. Silakan konfirmasi ulang."
                    .to_string()
            })?;
        if self.revoked_conn_ids.contains(&still_here.connection_id) {
            return Err(
                "Koneksi ini sebelumnya dicabut. Sambungkan ulang perangkat untuk izin baru."
                    .into(),
            );
        }
        if let Some(existing) = self
            .active_sessions
            .values()
            .find(|s| s.connection_id == still_here.connection_id)
        {
            return Ok(existing.clone());
        }
        self.bump_gen();
        let ses = SessionView {
            session_id: make_opaque_id("S"),
            source_kind: SourceKind::HotspotClient,
            connection_id: still_here.connection_id.clone(),
            display_label: still_here.display_name.clone(),
            ip: still_here.ip.clone(),
            mac: still_here.mac.clone(),
            started_at: now,
            ended_at: None,
            state,
            stop_reason: String::new(),
            quality: if state == SessionStateKind::Limited {
                "limited".into()
            } else {
                "ok".into()
            },
            read_revoked: false,
            rx_bytes: (state != SessionStateKind::Limited).then_some(0),
            tx_bytes: (state != SessionStateKind::Limited).then_some(0),
            pkts_captured: 0,
            pkts_dropped: 0,
            pkts_truncated: 0,
            packet_status: if state == SessionStateKind::Limited {
                "tidak direkam"
            } else {
                "aktif"
            }
            .into(),
            retention_until: None,
        };
        self.active_sessions
            .insert(ses.session_id.clone(), ses.clone());
        Ok(ses)
    }

    /// Invalidate only the single binding whose address or WLAN association
    /// changed. A second phone must never end the first phone's session.
    pub fn forget_connection(&mut self, connection_id:&str,now:i64)->Option<SessionView> {
        self.connected_conn_ids.retain(|_, (cid,_)| cid!=connection_id);
        let sid=self.active_sessions.values().find(|s| s.source_kind==SourceKind::HotspotClient && s.connection_id==connection_id)?.session_id.clone();
        self.stop_session(&sid,"identity_changed",now)
    }

    pub fn stop_session(
        &mut self,
        session_id: &str,
        reason: &str,
        now: i64,
    ) -> Option<SessionView> {
        let mut s = self.active_sessions.remove(session_id)?;
        s.ended_at = Some(now);
        s.state = SessionStateKind::Stopped;
        s.stop_reason = reason.into();
        if s.source_kind == SourceKind::HotspotClient && reason == "consent_revoked" {
            self.revoked_conn_ids.insert(s.connection_id.clone());
        }
        if s.source_kind == SourceKind::Laptop {
            self.user_stopped_this_run = true;
        }
        self.bump_gen();
        Some(s)
    }

    pub fn stop_all(&mut self, reason: &str, now: i64) -> Vec<SessionView> {
        let ids: Vec<String> = self.active_sessions.keys().cloned().collect();
        let mut stopped = Vec::with_capacity(ids.len());
        for id in ids {
            if let Some(mut s) = self.active_sessions.remove(&id) {
                s.ended_at = Some(now);
                s.state = SessionStateKind::Stopped;
                s.stop_reason = reason.into();
                stopped.push(s);
            }
        }
        self.user_stopped_this_run = true;
        if !stopped.is_empty() {
            self.bump_gen();
        }
        stopped
    }

    /// Sleep / adapter change: terminate all hotspot client detail sessions and require reconfirmation!
    pub fn handle_network_uncertainty(&mut self, reason: &str, now: i64) -> Vec<SessionView> {
        self.connected_conn_ids.clear();
        let hs_ids: Vec<String> = self
            .active_sessions
            .iter()
            .filter(|(_, s)| s.source_kind == SourceKind::HotspotClient)
            .map(|(k, _)| k.clone())
            .collect();
        let mut stopped = Vec::new();
        for id in hs_ids {
            if let Some(mut s) = self.active_sessions.remove(&id) {
                s.ended_at = Some(now);
                s.state = SessionStateKind::Stopped;
                s.stop_reason = reason.into();
                stopped.push(s);
            }
        }
        if !stopped.is_empty() {
            self.bump_gen();
        }
        stopped
    }

    pub fn touch_heartbeat(&mut self, now: i64) {
        self.last_heartbeat_ts = now;
    }

    pub fn check_heartbeat_expired(&mut self, now: i64) -> Vec<SessionView> {
        if !self.active_sessions.is_empty()
            && now - self.last_heartbeat_ts >= HEARTBEAT_TIMEOUT_SECS
        {
            return self.stop_all("heartbeat_timeout", now);
        }
        Vec::new()
    }

    pub fn active_count(&self) -> usize {
        self.active_sessions.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn laptop_autostart_and_stop_do_not_double_or_restart() {
        let mut sm = SessionManager::new(100);
        assert!(
            sm.maybe_auto_start_laptop(false, 100, SessionStateKind::Recording)
                .is_none()
        );
        let s1 = sm
            .maybe_auto_start_laptop(true, 101, SessionStateKind::Recording)
            .unwrap();
        assert!(
            sm.maybe_auto_start_laptop(true, 102, SessionStateKind::Recording)
                .is_none()
        );
        sm.stop_all("user_stop", 110);
        assert!(
            sm.maybe_auto_start_laptop(true, 120, SessionStateKind::Recording)
                .is_none()
        );
        assert_eq!(s1.source_kind, SourceKind::Laptop);
        assert_eq!(sm.active_count(), 0);
    }

    #[test]
    fn hotspot_reconnect_and_revoke_never_inherit_consent() {
        let mut sm = SessionManager::new(100);
        let obs = vec![(
            "HP A".into(),
            Some("192.168.137.12".into()),
            Some("AA:BB:CC:00:00:0A".into()),
        )];
        let (clients1, _) = sm.reconcile_hotspot_clients(true, &obs, 100);
        let c1 = &clients1[0];
        let pend = PendingConsent {
            connection_id: c1.connection_id.clone(),
            display_name: c1.display_name.clone(),
            ip: c1.ip.clone(),
            mac: c1.mac.clone(),
            opened_at: 100,
        };
        let ses = sm
            .grant_client_consent(&pend, &clients1, 101, SessionStateKind::Recording)
            .unwrap();
        assert_eq!(sm.active_count(), 1);

        let (refresh, _) = sm.reconcile_hotspot_clients(true, &obs, 108);
        assert_eq!(refresh[0].connected_since, 100);
        assert!(refresh[0].authorized);

        // Disconnect HP A
        let (_, ended) = sm.reconcile_hotspot_clients(true, &[], 110);
        assert_eq!(ended.len(), 1);
        assert_eq!(ended[0].session_id, ses.session_id);

        // Reconnect with IDENTICAL name, IP, and MAC -> new connection_id, NOT authorized!
        let (clients2, _) = sm.reconcile_hotspot_clients(true, &obs, 120);
        assert_ne!(clients2[0].connection_id, c1.connection_id);
        assert!(!clients2[0].authorized);
        // Stale consent dialog must fail!
        assert!(
            sm.grant_client_consent(&pend, &clients2, 121, SessionStateKind::Recording)
                .is_err()
        );

        // Hotspot off terminates remaining sessions
        let pend2 = PendingConsent {
            connection_id: clients2[0].connection_id.clone(),
            display_name: clients2[0].display_name.clone(),
            ip: clients2[0].ip.clone(),
            mac: clients2[0].mac.clone(),
            opened_at: 122,
        };
        sm.grant_client_consent(&pend2, &clients2, 122, SessionStateKind::Recording)
            .unwrap();
        let (_, ended2) = sm.reconcile_hotspot_clients(false, &[], 130);
        assert_eq!(ended2.len(), 1);
        assert_eq!(ended2[0].stop_reason, "hotspot_off");
    }

    #[test]
    fn heartbeat_timeout_stops_active_sessions_within_5s() {
        let mut sm = SessionManager::new(100);
        sm.start_laptop_session(100, SessionStateKind::Recording, "");
        assert!(sm.check_heartbeat_expired(104).is_empty());
        let stopped = sm.check_heartbeat_expired(105);
        assert_eq!(stopped.len(), 1);
        assert_eq!(stopped[0].stop_reason, "heartbeat_timeout");
    }
}
