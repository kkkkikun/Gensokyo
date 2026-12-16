//! Bounded family-scoped Linux kernel keyring (`add_key`, `request_key`,
//! `keyctl`).
//!
//! Stores user/keyring/logon keys behind a family-shared `KeyringStore` on the
//! sole-hart SIE=0 kernel boundary. Supports standard special keyring IDs
//! (`KEY_SPEC_THREAD_KEYRING` through `KEY_SPEC_SESSION_KEYRING`), key lookup,
//! update, revoke, invalidate, link/unlink, describe, read, and timeout checks.

use alloc::vec::Vec;

pub const KEY_SPEC_THREAD_KEYRING: i32 = -1;
pub const KEY_SPEC_PROCESS_KEYRING: i32 = -2;
pub const KEY_SPEC_SESSION_KEYRING: i32 = -3;
pub const KEY_SPEC_USER_KEYRING: i32 = -4;
pub const KEY_SPEC_USER_SESSION_KEYRING: i32 = -5;
pub const KEY_SPEC_GROUP_KEYRING: i32 = -6;
pub const KEY_SPEC_REQKEY_AUTH_KEY: i32 = -7;

pub const KEYCTL_GET_KEYRING_ID: i32 = 0;
pub const KEYCTL_JOIN_SESSION_KEYRING: i32 = 1;
pub const KEYCTL_UPDATE: i32 = 2;
pub const KEYCTL_REVOKE: i32 = 3;
pub const KEYCTL_CHOWN: i32 = 4;
pub const KEYCTL_SETPERM: i32 = 5;
pub const KEYCTL_DESCRIBE: i32 = 6;
pub const KEYCTL_CLEAR: i32 = 7;
pub const KEYCTL_LINK: i32 = 8;
pub const KEYCTL_UNLINK: i32 = 9;
pub const KEYCTL_SEARCH: i32 = 10;
pub const KEYCTL_READ: i32 = 11;
pub const KEYCTL_SET_REQKEY_KEYRING: i32 = 14;
pub const KEYCTL_SET_TIMEOUT: i32 = 15;
pub const KEYCTL_ASSUME_AUTHORITY: i32 = 16;
pub const KEYCTL_INVALIDATE: i32 = 21;
pub const KEYCTL_GET_PERSISTENT: i32 = 22;

const MAX_KEYS: usize = 128;
const MAX_PAYLOAD: usize = 32767;

#[derive(Clone)]
pub struct KeyEntry {
    pub serial: i32,
    pub key_type: Vec<u8>,
    pub description: Vec<u8>,
    pub payload: Vec<u8>,
    pub uid: u32,
    pub gid: u32,
    pub perm: u32,
    pub revoked: bool,
    pub expires_at: Option<i64>,
    pub links: Vec<i32>,
}

pub struct KeyringStore {
    keys: Vec<KeyEntry>,
    next_serial: i32,
    thread_ring: i32,
    process_ring: i32,
    session_ring: i32,
    user_ring: i32,
    user_session_ring: i32,
    reqkey_default: i32,
}

impl Default for KeyringStore {
    fn default() -> Self {
        Self::new()
    }
}

impl KeyringStore {
    pub fn new() -> Self {
        let mut s = Self {
            keys: Vec::new(),
            next_serial: 100,
            thread_ring: 0,
            process_ring: 0,
            session_ring: 0,
            user_ring: 0,
            user_session_ring: 0,
            reqkey_default: 0,
        };
        s.thread_ring = s.create_ring(b"_tid", 0, 0);
        s.process_ring = s.create_ring(b"_pid", 0, 0);
        s.session_ring = s.create_ring(b"_ses", 0, 0);
        s.user_ring = s.create_ring(b"_uid.0", 0, 0);
        s.user_session_ring = s.create_ring(b"_uid_ses.0", 0, 0);
        s
    }

    fn create_ring(&mut self, desc: &[u8], uid: u32, gid: u32) -> i32 {
        let serial = self.next_serial;
        self.next_serial += 1;
        self.keys.push(KeyEntry {
            serial,
            key_type: b"keyring".to_vec(),
            description: desc.to_vec(),
            payload: Vec::new(),
            uid,
            gid,
            perm: 0x3f3f_0000,
            revoked: false,
            expires_at: None,
            links: Vec::new(),
        });
        serial
    }

    pub fn resolve_ring(&self, id: i32) -> Result<i32, i64> {
        let serial = match id {
            KEY_SPEC_THREAD_KEYRING => self.thread_ring,
            KEY_SPEC_PROCESS_KEYRING => self.process_ring,
            KEY_SPEC_SESSION_KEYRING => self.session_ring,
            KEY_SPEC_USER_KEYRING => self.user_ring,
            KEY_SPEC_USER_SESSION_KEYRING => self.user_session_ring,
            KEY_SPEC_GROUP_KEYRING | KEY_SPEC_REQKEY_AUTH_KEY => return Err(-126), // ENOKEY
            n if n > 0 => n,
            _ => return Err(-22),
        };
        let entry = self
            .keys
            .iter()
            .find(|k| k.serial == serial)
            .ok_or(-126i64)?;
        if entry.revoked {
            return Err(-128); // EKEYREVOKED
        }
        Ok(serial)
    }

    pub fn add_key(
        &mut self,
        key_type: &[u8],
        desc: &[u8],
        payload: &[u8],
        ring_id: i32,
        uid: u32,
        gid: u32,
    ) -> Result<i32, i64> {
        if key_type.is_empty() || key_type.len() > 32 || desc.len() > 4096 {
            return Err(-22);
        }
        if key_type[0] == b'.' {
            return Err(-1); // EPERM for internal dot-prefixed types
        }
        let known = matches!(
            key_type,
            b"user" | b"logon" | b"keyring" | b"big_key" | b"encrypted" | b"trusted"
        );
        if !known {
            return Err(-19); // ENODEV
        }
        if key_type == b"keyring" && !payload.is_empty() {
            return Err(-22);
        }
        if key_type == b"user" && (payload.is_empty() || payload.len() > MAX_PAYLOAD) {
            return Err(-22);
        }
        if key_type == b"logon"
            && (desc.is_empty()
                || !desc.contains(&b':')
                || payload.is_empty()
                || payload.len() > MAX_PAYLOAD)
        {
            return Err(-22);
        }
        if desc.is_empty() && key_type != b"keyring" {
            return Err(-22);
        }
        let target_ring = self.resolve_ring(ring_id)?;
        let is_ring = self
            .keys
            .iter()
            .find(|k| k.serial == target_ring)
            .is_some_and(|k| k.key_type == b"keyring");
        if !is_ring {
            return Err(-20); // ENOTDIR
        }
        // Update existing key with same type + description in target ring.
        let existing_id = self
            .keys
            .iter()
            .find(|k| k.serial == target_ring)
            .and_then(|ring| {
                ring.links.iter().copied().find(|&cid| {
                    self.keys.iter().any(|k| {
                        k.serial == cid
                            && !k.revoked
                            && k.key_type == key_type
                            && k.description == desc
                    })
                })
            });
        if let Some(cid) = existing_id {
            if let Some(k) = self.keys.iter_mut().find(|k| k.serial == cid) {
                if k.key_type != b"keyring" {
                    k.payload = payload.to_vec();
                }
                return Ok(cid);
            }
        }
        if self.keys.len() >= MAX_KEYS {
            return Err(-122); // EDQUOT
        }
        let serial = self.next_serial;
        self.next_serial += 1;
        self.keys.push(KeyEntry {
            serial,
            key_type: key_type.to_vec(),
            description: desc.to_vec(),
            payload: payload.to_vec(),
            uid,
            gid,
            perm: 0x3f3f_0000,
            revoked: false,
            expires_at: None,
            links: Vec::new(),
        });
        if let Some(ring) = self.keys.iter_mut().find(|k| k.serial == target_ring) {
            ring.links.push(serial);
        }
        Ok(serial)
    }

    pub fn request_key(
        &mut self,
        key_type: &[u8],
        desc: &[u8],
        dest_ring_id: i32,
        now_secs: i64,
    ) -> Result<i32, i64> {
        if key_type.is_empty() || desc.is_empty() {
            return Err(-22);
        }
        if !matches!(key_type, b"user" | b"logon" | b"keyring" | b"big_key") {
            return Err(-19);
        }
        let mut revoked_hit = false;
        let mut expired_hit = false;
        let found = self
            .keys
            .iter()
            .find(|k| {
                if k.key_type == key_type && k.description == desc {
                    if k.revoked {
                        revoked_hit = true;
                        false
                    } else if k.expires_at.is_some_and(|exp| now_secs >= exp) {
                        expired_hit = true;
                        false
                    } else {
                        true
                    }
                } else {
                    false
                }
            })
            .map(|k| k.serial);
        let found = match found {
            Some(s) => s,
            None => {
                return Err(if expired_hit {
                    -127 // EKEYEXPIRED
                } else if revoked_hit {
                    -128 // EKEYREVOKED
                } else {
                    -126 // ENOKEY
                });
            }
        };
        if dest_ring_id != 0 {
            let dest = self.resolve_ring(dest_ring_id)?;
            if let Some(ring) = self.keys.iter_mut().find(|k| k.serial == dest) {
                if ring.key_type != b"keyring" {
                    return Err(-20);
                }
                if !ring.links.contains(&found) {
                    ring.links.push(found);
                }
            }
        }
        Ok(found)
    }

    pub fn set_timeout(&mut self, id: i32, timeout_secs: u32, now_secs: i64) -> Result<(), i64> {
        let serial = self.resolve_ring(id)?;
        let entry = self
            .keys
            .iter_mut()
            .find(|k| k.serial == serial)
            .ok_or(-126i64)?;
        entry.expires_at = if timeout_secs == 0 {
            None
        } else {
            Some(now_secs.saturating_add(i64::from(timeout_secs)))
        };
        Ok(())
    }

    pub fn join_session(&mut self, name: Option<&[u8]>, uid: u32, gid: u32) -> Result<i32, i64> {
        if let Some(desc) = name {
            if desc.is_empty() || desc.len() > 4096 {
                return Err(-22);
            }
            // Linux security/keys/key.c reserves leading-dot keyring names
            // (e.g. `.builtin_trusted_keys`) for internal kernel use.
            if desc.starts_with(b".") {
                return Err(-1);
            }
            if let Some(existing) = self
                .keys
                .iter()
                .find(|k| !k.revoked && k.key_type == b"keyring" && k.description == desc)
                .map(|k| k.serial)
            {
                self.session_ring = existing;
                return Ok(existing);
            }
            if self.keys.len() >= MAX_KEYS {
                return Err(-122);
            }
            let serial = self.create_ring(desc, uid, gid);
            self.session_ring = serial;
            Ok(serial)
        } else {
            if self.keys.len() >= MAX_KEYS {
                return Err(-122);
            }
            let serial = self.create_ring(b"_ses", uid, gid);
            self.session_ring = serial;
            Ok(serial)
        }
    }

    pub fn get(&self, id: i32) -> Result<&KeyEntry, i64> {
        let serial = self.resolve_ring(id)?;
        self.keys.iter().find(|k| k.serial == serial).ok_or(-126)
    }

    pub fn update(&mut self, id: i32, payload: &[u8]) -> Result<(), i64> {
        if payload.len() > MAX_PAYLOAD {
            return Err(-22);
        }
        let serial = self.resolve_ring(id)?;
        let entry = self
            .keys
            .iter_mut()
            .find(|k| k.serial == serial)
            .ok_or(-126i64)?;
        if entry.key_type == b"keyring" {
            return Err(-95); // EOPNOTSUPP
        }
        if payload.is_empty() {
            return Err(-22);
        }
        entry.payload = payload.to_vec();
        Ok(())
    }

    pub fn revoke(&mut self, id: i32) -> Result<(), i64> {
        let serial = self.resolve_ring(id)?;
        if let Some(entry) = self.keys.iter_mut().find(|k| k.serial == serial) {
            entry.revoked = true;
            Ok(())
        } else {
            Err(-126)
        }
    }

    pub fn invalidate(&mut self, id: i32) -> Result<(), i64> {
        let serial = self.resolve_ring(id)?;
        self.keys.retain(|k| k.serial != serial);
        for k in &mut self.keys {
            k.links.retain(|&c| c != serial);
        }
        Ok(())
    }

    pub fn clear(&mut self, id: i32) -> Result<(), i64> {
        let serial = self.resolve_ring(id)?;
        let entry = self
            .keys
            .iter_mut()
            .find(|k| k.serial == serial)
            .ok_or(-126i64)?;
        if entry.key_type != b"keyring" {
            return Err(-95);
        }
        entry.links.clear();
        Ok(())
    }

    pub fn link(&mut self, key_id: i32, ring_id: i32) -> Result<(), i64> {
        let ks = self.resolve_ring(key_id)?;
        let rs = self.resolve_ring(ring_id)?;
        if ks == rs {
            return Err(-35); // EDEADLK
        }
        let ring = self
            .keys
            .iter_mut()
            .find(|k| k.serial == rs)
            .ok_or(-126i64)?;
        if ring.key_type != b"keyring" {
            return Err(-20);
        }
        if !ring.links.contains(&ks) {
            ring.links.push(ks);
        }
        Ok(())
    }

    pub fn unlink(&mut self, key_id: i32, ring_id: i32) -> Result<(), i64> {
        let ks = self.resolve_ring(key_id)?;
        let rs = self.resolve_ring(ring_id)?;
        let ring = self
            .keys
            .iter_mut()
            .find(|k| k.serial == rs)
            .ok_or(-126i64)?;
        if ring.key_type != b"keyring" {
            return Err(-20);
        }
        let before = ring.links.len();
        ring.links.retain(|&c| c != ks);
        if ring.links.len() == before {
            return Err(-2); // ENOENT
        }
        Ok(())
    }

    pub fn search(
        &mut self,
        ring_id: i32,
        key_type: &[u8],
        desc: &[u8],
        dest_ring_id: i32,
    ) -> Result<i32, i64> {
        let rs = self.resolve_ring(ring_id)?;
        let ring = self.keys.iter().find(|k| k.serial == rs).ok_or(-126i64)?;
        if ring.key_type != b"keyring" {
            return Err(-20);
        }
        let links = ring.links.clone();
        let found = links
            .into_iter()
            .find(|&cid| {
                self.keys.iter().any(|k| {
                    k.serial == cid && !k.revoked && k.key_type == key_type && k.description == desc
                })
            })
            .ok_or(-126i64)?;
        if dest_ring_id != 0 {
            self.link(found, dest_ring_id)?;
        }
        Ok(found)
    }

    pub fn read_key(&self, id: i32) -> Result<Vec<u8>, i64> {
        let entry = self.get(id)?;
        if entry.key_type == b"logon" {
            return Err(-95); // EOPNOTSUPP: logon keys cannot be read from userspace
        }
        if entry.key_type == b"keyring" {
            let mut out = Vec::with_capacity(entry.links.len() * 4);
            for &cid in &entry.links {
                out.extend_from_slice(&cid.to_le_bytes());
            }
            Ok(out)
        } else {
            Ok(entry.payload.clone())
        }
    }

    pub fn describe(&self, id: i32) -> Result<Vec<u8>, i64> {
        let entry = self.get(id)?;
        let mut out = Vec::new();
        out.extend_from_slice(&entry.key_type);
        out.push(b';');
        out.extend_from_slice(
            alloc::format!("{};{};{:08x};", entry.uid, entry.gid, entry.perm).as_bytes(),
        );
        out.extend_from_slice(&entry.description);
        out.push(0);
        Ok(out)
    }

    pub fn set_perm(&mut self, id: i32, perm: u32) -> Result<(), i64> {
        if perm & !0x3f3f_3f3f != 0 {
            return Err(-22);
        }
        let serial = self.resolve_ring(id)?;
        if let Some(entry) = self.keys.iter_mut().find(|k| k.serial == serial) {
            entry.perm = perm;
            Ok(())
        } else {
            Err(-126)
        }
    }

    pub fn set_reqkey_default(&mut self, which: i32) -> Result<i32, i64> {
        if which == -1 {
            return Ok(self.reqkey_default);
        }
        if !(0..=7).contains(&which) {
            return Err(-22);
        }
        let prev = self.reqkey_default;
        self.reqkey_default = which;
        Ok(prev)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn join_session_rejects_reserved_leading_dot_names() {
        let mut store = KeyringStore::default();
        assert_eq!(
            store.join_session(Some(b".builtin_trusted_keys"), 0, 0),
            Err(-1)
        );
        assert!(store.join_session(Some(b"user_session"), 0, 0).is_ok());
    }
}
