//! Pilha de leases em memoria para suportar multiplos processos simultaneos
//! (`nvpanel-run`) e restauracao deterministica apos `SIGKILL` via
//! `NameOwnerChanged`.

use nvpanel_core::{GpuProfile, LeaseInfo};
use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum LeaseError {
    #[error("lease '{0}' nao encontrado")]
    NotFound(String),
    #[error("chamador '{caller}' nao autorizado a liberar lease '{lease_id}' de '{owner}'")]
    Unauthorized {
        lease_id: String,
        owner: String,
        caller: String,
    },
}

#[derive(Debug, Clone)]
struct LeaseRecord {
    info: LeaseInfo,
    profile: GpuProfile,
}

#[derive(Debug, Clone)]
pub struct LeaseManager {
    base_profile: GpuProfile,
    leases: Vec<LeaseRecord>,
    next_seq: u64,
}

impl LeaseManager {
    pub fn new(base_profile: GpuProfile) -> Self {
        Self {
            base_profile,
            leases: Vec::new(),
            next_seq: 1,
        }
    }

    /// Atualiza o perfil base do usuario/boot. Retorna `true` se nao houver leases
    /// ativos (indicando que o novo perfil base deve ser aplicado imediatamente).
    pub fn set_base_profile(&mut self, profile: GpuProfile) -> bool {
        self.base_profile = profile;
        self.leases.is_empty()
    }

    /// Limpa todos os leases ativos e define um novo perfil base (usado em `reset_to_stock`).
    pub fn clear_and_set_base(&mut self, profile: GpuProfile) {
        self.leases.clear();
        self.base_profile = profile;
    }

    pub fn base_profile(&self) -> &GpuProfile {
        &self.base_profile
    }

    /// Empilha um novo lease e retorna o `LeaseInfo` criado junto com o perfil
    /// efetivo ativo (topo da pilha).
    pub fn acquire(
        &mut self,
        owner_bus_name: impl Into<String>,
        profile: GpuProfile,
        pid: u32,
        now_unix_secs: u64,
    ) -> (LeaseInfo, &GpuProfile) {
        let lease_id = format!("lease-{}-{pid}", self.next_seq);
        self.next_seq += 1;

        let info = LeaseInfo {
            lease_id,
            owner_bus_name: owner_bus_name.into(),
            profile_name: profile.name.clone(),
            pid,
            acquired_unix_secs: now_unix_secs,
        };

        self.leases.push(LeaseRecord {
            info: info.clone(),
            profile,
        });

        (info, self.effective_profile())
    }

    /// Remove um lease pelo ID verificando se pertence ao `caller_bus_name`.
    /// Retorna `Some(novo_perfil_ativo)` somente se o topo da pilha mudou (ou
    /// voltou para `base_profile`), evitando reaplicacoes desnecessarias no hardware.
    pub fn release_by_id(
        &mut self,
        lease_id: &str,
        caller_bus_name: &str,
    ) -> Result<Option<&GpuProfile>, LeaseError> {
        let idx = self
            .leases
            .iter()
            .position(|rec| rec.info.lease_id == lease_id)
            .ok_or_else(|| LeaseError::NotFound(lease_id.to_owned()))?;

        if self.leases[idx].info.owner_bus_name != caller_bus_name {
            return Err(LeaseError::Unauthorized {
                lease_id: lease_id.to_owned(),
                owner: self.leases[idx].info.owner_bus_name.clone(),
                caller: caller_bus_name.to_owned(),
            });
        }

        let was_top = idx + 1 == self.leases.len();
        self.leases.remove(idx);

        if was_top {
            Ok(Some(self.effective_profile()))
        } else {
            Ok(None)
        }
    }

    /// Remove um lease arbitrario pelo ID (para revogacao administrativa autorizada
    /// via Polkit na Fase 1B), retornando `Some(novo_perfil_ativo)` se o topo mudou.
    pub fn force_release_by_id(
        &mut self,
        lease_id: &str,
    ) -> Result<Option<&GpuProfile>, LeaseError> {
        let idx = self
            .leases
            .iter()
            .position(|rec| rec.info.lease_id == lease_id)
            .ok_or_else(|| LeaseError::NotFound(lease_id.to_owned()))?;

        let was_top = idx + 1 == self.leases.len();
        self.leases.remove(idx);

        if was_top {
            Ok(Some(self.effective_profile()))
        } else {
            Ok(None)
        }
    }

    /// Remove todos os leases pertencentes a um cliente D-Bus desconectado
    /// (`NameOwnerChanged` com `new_owner == ""`). Retorna `Some(novo_perfil_ativo)`
    /// somente se o perfil efetivo (topo ou `base_profile`) mudou.
    pub fn release_all_for_owner(&mut self, owner_bus_name: &str) -> Option<&GpuProfile> {
        let prev_top_id = self.leases.last().map(|rec| rec.info.lease_id.clone());
        let before_len = self.leases.len();

        self.leases
            .retain(|rec| rec.info.owner_bus_name != owner_bus_name);

        if self.leases.len() == before_len {
            return None;
        }

        let new_top_id = self.leases.last().map(|rec| rec.info.lease_id.as_str());
        if prev_top_id.as_deref() != new_top_id {
            Some(self.effective_profile())
        } else {
            None
        }
    }

    pub fn list(&self) -> Vec<LeaseInfo> {
        self.leases.iter().map(|rec| rec.info.clone()).collect()
    }

    pub fn len(&self) -> usize {
        self.leases.len()
    }

    pub fn is_empty(&self) -> bool {
        self.leases.is_empty()
    }

    pub fn effective_profile(&self) -> &GpuProfile {
        self.leases
            .last()
            .map(|rec| &rec.profile)
            .unwrap_or(&self.base_profile)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named_profile(name: &str, power_mw: u32) -> GpuProfile {
        let mut p = GpuProfile::stock_default();
        p.name = name.to_owned();
        p.power_limit_mw = power_mw;
        p
    }

    #[test]
    fn stack_handles_intermediate_release_disconnect_and_base_fallback() {
        let base = named_profile("base", 120_000);
        let prof_a = named_profile("game-a", 130_000);
        let prof_b = named_profile("game-b", 135_000);
        let prof_c = named_profile("game-c", 140_000);

        let mut mgr = LeaseManager::new(base.clone());
        assert_eq!(mgr.effective_profile(), &base);
        assert!(mgr.is_empty());

        // Adquire A -> B -> C
        let (lease_a, active) = mgr.acquire(":1.10", prof_a.clone(), 1001, 100);
        assert_eq!(active, &prof_a);

        let (lease_b, active) = mgr.acquire(":1.20", prof_b.clone(), 1002, 101);
        assert_eq!(active, &prof_b);

        let (lease_c, active) = mgr.acquire(":1.30", prof_c.clone(), 1003, 102);
        assert_eq!(active, &prof_c);
        assert_eq!(mgr.len(), 3);

        // Chamador errado nao pode liberar lease de outro dono
        assert_eq!(
            mgr.release_by_id(&lease_b.lease_id, ":1.99"),
            Err(LeaseError::Unauthorized {
                lease_id: lease_b.lease_id.clone(),
                owner: String::from(":1.20"),
                caller: String::from(":1.99"),
            })
        );

        // Remover lease intermediario B NAO muda o topo C
        let changed = mgr.release_by_id(&lease_b.lease_id, ":1.20").unwrap();
        assert_eq!(changed, None);
        assert_eq!(mgr.effective_profile(), &prof_c);
        assert_eq!(mgr.list().len(), 2);

        // Desconexao brusca do dono de C volta imediatamente para A
        let next = mgr.release_all_for_owner(":1.30");
        assert_eq!(next, Some(&prof_a));
        assert_eq!(mgr.effective_profile(), &prof_a);
        assert_eq!(mgr.len(), 1);

        // Desconexao repetida ou de cliente inexistente nao dispara reaplicacao
        assert_eq!(mgr.release_all_for_owner(":1.30"), None);
        assert_eq!(mgr.release_all_for_owner(":1.999"), None);

        // Remover A volta para base_profile
        let back_to_base = mgr.release_by_id(&lease_a.lease_id, ":1.10").unwrap();
        assert_eq!(back_to_base, Some(&base));
        assert_eq!(mgr.effective_profile(), &base);
        assert!(mgr.is_empty());

        // Lease ja removido retorna NotFound
        assert_eq!(
            mgr.release_by_id(&lease_c.lease_id, ":1.30"),
            Err(LeaseError::NotFound(lease_c.lease_id))
        );
    }

    #[test]
    fn disconnect_of_non_top_owner_does_not_reapply() {
        let base = named_profile("base", 120_000);
        let prof_a = named_profile("game-a", 130_000);
        let prof_b = named_profile("game-b", 140_000);

        let mut mgr = LeaseManager::new(base);
        let _ = mgr.acquire(":1.10", prof_a, 2001, 200);
        let _ = mgr.acquire(":1.20", prof_b.clone(), 2002, 201);

        assert_eq!(mgr.release_all_for_owner(":1.10"), None);
        assert_eq!(mgr.effective_profile(), &prof_b);
        assert_eq!(mgr.len(), 1);
    }
}
