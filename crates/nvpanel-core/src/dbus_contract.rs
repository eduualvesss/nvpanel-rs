//! Contrato D-Bus canonico para `org.nvpanel.Daemon` e `org.nvpanel.Kde`,
//! derivado diretamente de `zbus::zvariant::Type::SIGNATURE` dos tipos planos
//! definidos em `nvpanel-core`.
//!
//! ## D-Bus Interface Versioning Policy
//!
//! - `DBUS_CONTRACT_VERSION` tracks the canonical wire contract (`"0.1.0"`).
//! - All IPC structs (`GpuProfile`, `GpuTelemetry`, `SystemDiagnostics`, etc.)
//!   must remain flat `zvariant::Type` structs (no `Option<T>`, no heterogeneous
//!   enums, no dynamic `v` variants).
//! - Within a minor contract series, existing method signatures on
//!   `org.nvpanel.Daemon` and `org.nvpanel.Kde` are immutable (golden-tested by
//!   `e2e_09_dbus_contract_golden`).
//! - Breaking signature changes must introduce a versioned interface name
//!   (e.g., `org.nvpanel.Daemon2`) rather than mutating existing method signatures
//!   in place, allowing old and new clients to negotiate via `SystemDiagnostics`
//!   (`daemon_version`) and standard D-Bus introspection.

use crate::{
    ColorCalibration, ColorProfileTarget, ColorRangeKind, ColorSpaceKind, CustomModeRequest,
    DisplayOutputInfo, DisplayScalingCapabilities, GpuProfile, GpuTelemetry, KdeDiagnostics,
    LeaseInfo, PendingDisplayChange, SystemDiagnostics, VfPoint,
};
use std::collections::BTreeMap;
use zbus::zvariant::Type;

pub const DBUS_CONTRACT_VERSION: &str = "0.1.0";

pub const POLKIT_ACTION_APPLY_PROFILE: &str = "org.nvpanel.daemon.apply-profile";
pub const POLKIT_ACTION_MANAGE_PROFILES: &str = "org.nvpanel.daemon.manage-profiles";
pub const POLKIT_ACTION_ACQUIRE_LEASE: &str = "org.nvpanel.daemon.acquire-lease";
pub const POLKIT_ACTION_MANAGE_DISPLAY: &str = "org.nvpanel.daemon.manage-display";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MethodContract {
    pub name: &'static str,
    pub is_mutable: bool,
    pub polkit_action: &'static str,
    pub arg_signatures: Vec<String>,
    pub return_signatures: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IntrospectedMethod {
    pub name: String,
    pub arg_signatures: Vec<String>,
    pub return_signatures: Vec<String>,
}

fn sig<T: Type>() -> String {
    T::SIGNATURE.to_string()
}

/// Contrato canonico dos 22 metodos de `org.nvpanel.Daemon`.
pub fn daemon_method_contracts() -> Vec<MethodContract> {
    vec![
        // Somente leitura (10)
        MethodContract {
            name: "GetTelemetry",
            is_mutable: false,
            polkit_action: "",
            arg_signatures: vec![],
            return_signatures: vec![sig::<GpuTelemetry>()],
        },
        MethodContract {
            name: "GetDiagnostics",
            is_mutable: false,
            polkit_action: "",
            arg_signatures: vec![],
            return_signatures: vec![sig::<SystemDiagnostics>()],
        },
        MethodContract {
            name: "GetVfCurve",
            is_mutable: false,
            polkit_action: "",
            arg_signatures: vec![],
            return_signatures: vec![sig::<Vec<VfPoint>>()],
        },
        MethodContract {
            name: "ListProfiles",
            is_mutable: false,
            polkit_action: "",
            arg_signatures: vec![],
            return_signatures: vec![sig::<Vec<String>>()],
        },
        MethodContract {
            name: "GetProfile",
            is_mutable: false,
            polkit_action: "",
            arg_signatures: vec![sig::<String>()],
            return_signatures: vec![sig::<GpuProfile>()],
        },
        MethodContract {
            name: "GetBootProfile",
            is_mutable: false,
            polkit_action: "",
            arg_signatures: vec![],
            return_signatures: vec![sig::<GpuProfile>()],
        },
        MethodContract {
            name: "ListLeases",
            is_mutable: false,
            polkit_action: "",
            arg_signatures: vec![],
            return_signatures: vec![sig::<Vec<LeaseInfo>>()],
        },
        MethodContract {
            name: "GetRecentLogs",
            is_mutable: false,
            polkit_action: "",
            arg_signatures: vec![],
            return_signatures: vec![sig::<Vec<(u64, String, String)>>()],
        },
        MethodContract {
            name: "ListEdidCustomModes",
            is_mutable: false,
            polkit_action: "",
            arg_signatures: vec![sig::<String>()],
            return_signatures: vec![sig::<Vec<CustomModeRequest>>()],
        },
        MethodContract {
            name: "GetDisplayScalingCapabilities",
            is_mutable: false,
            polkit_action: "",
            arg_signatures: vec![sig::<String>()],
            return_signatures: vec![sig::<DisplayScalingCapabilities>()],
        },
        // Mutaveis com Polkit fail-closed (12)
        MethodContract {
            name: "ApplyProfile",
            is_mutable: true,
            polkit_action: POLKIT_ACTION_APPLY_PROFILE,
            arg_signatures: vec![sig::<GpuProfile>()],
            return_signatures: vec![],
        },
        MethodContract {
            name: "ApplyVfCurve",
            is_mutable: true,
            polkit_action: POLKIT_ACTION_APPLY_PROFILE,
            arg_signatures: vec![sig::<BTreeMap<u8, i32>>()],
            return_signatures: vec![],
        },
        MethodContract {
            name: "ApplySavedProfile",
            is_mutable: true,
            polkit_action: POLKIT_ACTION_APPLY_PROFILE,
            arg_signatures: vec![sig::<String>()],
            return_signatures: vec![],
        },
        MethodContract {
            name: "ResetToStock",
            is_mutable: true,
            polkit_action: POLKIT_ACTION_APPLY_PROFILE,
            arg_signatures: vec![],
            return_signatures: vec![],
        },
        MethodContract {
            name: "SaveProfile",
            is_mutable: true,
            polkit_action: POLKIT_ACTION_MANAGE_PROFILES,
            arg_signatures: vec![sig::<GpuProfile>()],
            return_signatures: vec![],
        },
        MethodContract {
            name: "DeleteProfile",
            is_mutable: true,
            polkit_action: POLKIT_ACTION_MANAGE_PROFILES,
            arg_signatures: vec![sig::<String>()],
            return_signatures: vec![],
        },
        MethodContract {
            name: "SetBootProfile",
            is_mutable: true,
            polkit_action: POLKIT_ACTION_MANAGE_PROFILES,
            arg_signatures: vec![sig::<GpuProfile>()],
            return_signatures: vec![],
        },
        MethodContract {
            name: "AcquireLease",
            is_mutable: true,
            polkit_action: POLKIT_ACTION_ACQUIRE_LEASE,
            arg_signatures: vec![sig::<String>(), sig::<u32>()],
            return_signatures: vec![sig::<LeaseInfo>()],
        },
        MethodContract {
            name: "ReleaseLease",
            is_mutable: true,
            polkit_action: POLKIT_ACTION_ACQUIRE_LEASE,
            arg_signatures: vec![sig::<String>()],
            return_signatures: vec![],
        },
        MethodContract {
            name: "AddEdidCustomMode",
            is_mutable: true,
            polkit_action: POLKIT_ACTION_MANAGE_DISPLAY,
            arg_signatures: vec![sig::<CustomModeRequest>()],
            return_signatures: vec![],
        },
        MethodContract {
            name: "RemoveEdidCustomMode",
            is_mutable: true,
            polkit_action: POLKIT_ACTION_MANAGE_DISPLAY,
            arg_signatures: vec![sig::<String>(), sig::<u32>()],
            return_signatures: vec![],
        },
        MethodContract {
            name: "ResetEdidOverride",
            is_mutable: true,
            polkit_action: POLKIT_ACTION_MANAGE_DISPLAY,
            arg_signatures: vec![sig::<String>()],
            return_signatures: vec![],
        },
    ]
}

/// Contrato canonico dos 14 metodos de `org.nvpanel.Kde`.
pub fn kde_method_contracts() -> Vec<MethodContract> {
    vec![
        MethodContract {
            name: "ListOutputs",
            is_mutable: false,
            polkit_action: "",
            arg_signatures: vec![],
            return_signatures: vec![sig::<Vec<DisplayOutputInfo>>()],
        },
        MethodContract {
            name: "GetDiagnostics",
            is_mutable: false,
            polkit_action: "",
            arg_signatures: vec![],
            return_signatures: vec![sig::<KdeDiagnostics>()],
        },
        MethodContract {
            name: "GetPendingChange",
            is_mutable: false,
            polkit_action: "",
            arg_signatures: vec![],
            return_signatures: vec![sig::<PendingDisplayChange>()],
        },
        MethodContract {
            name: "AddCustomMode",
            is_mutable: true,
            polkit_action: "",
            arg_signatures: vec![sig::<CustomModeRequest>()],
            return_signatures: vec![],
        },
        MethodContract {
            name: "RemoveCustomMode",
            is_mutable: true,
            polkit_action: "",
            arg_signatures: vec![sig::<String>(), sig::<u32>()],
            return_signatures: vec![],
        },
        MethodContract {
            name: "ApplyMode",
            is_mutable: true,
            polkit_action: "",
            arg_signatures: vec![sig::<String>(), sig::<String>()],
            return_signatures: vec![sig::<PendingDisplayChange>()],
        },
        MethodContract {
            name: "ConfirmDisplayChange",
            is_mutable: true,
            polkit_action: "",
            arg_signatures: vec![sig::<String>()],
            return_signatures: vec![],
        },
        MethodContract {
            name: "RevertDisplayChange",
            is_mutable: true,
            polkit_action: "",
            arg_signatures: vec![],
            return_signatures: vec![],
        },
        MethodContract {
            name: "SetIccProfile",
            is_mutable: true,
            polkit_action: "",
            arg_signatures: vec![
                sig::<String>(),
                sig::<ColorProfileTarget>(),
                sig::<String>(),
            ],
            return_signatures: vec![],
        },
        MethodContract {
            name: "SetVibrance",
            is_mutable: true,
            polkit_action: "",
            arg_signatures: vec![sig::<String>(), sig::<i32>()],
            return_signatures: vec![],
        },
        MethodContract {
            name: "ApplyColorCalibration",
            is_mutable: true,
            polkit_action: "",
            arg_signatures: vec![
                sig::<String>(),
                sig::<ColorProfileTarget>(),
                sig::<ColorCalibration>(),
            ],
            return_signatures: vec![sig::<String>()],
        },
        MethodContract {
            name: "ReapplySavedColor",
            is_mutable: true,
            polkit_action: "",
            arg_signatures: vec![],
            return_signatures: vec![sig::<u32>()],
        },
        MethodContract {
            name: "SetColorOutput",
            is_mutable: true,
            polkit_action: "",
            arg_signatures: vec![
                sig::<String>(),
                sig::<ColorSpaceKind>(),
                sig::<ColorRangeKind>(),
            ],
            return_signatures: vec![],
        },
        MethodContract {
            name: "GetRecentLogs",
            is_mutable: false,
            polkit_action: "",
            arg_signatures: vec![],
            return_signatures: vec![sig::<Vec<(u64, String, String)>>()],
        },
    ]
}

fn extract_xml_attr(tag: &str, attr: &str) -> Option<String> {
    let double = format!(r#"{attr}=""#);
    if let Some(pos) = tag.find(&double) {
        let rest = &tag[pos + double.len()..];
        let end = rest.find('"')?;
        return Some(rest[..end].to_owned());
    }
    let single = format!("{attr}='");
    if let Some(pos) = tag.find(&single) {
        let rest = &tag[pos + single.len()..];
        let end = rest.find('\'')?;
        return Some(rest[..end].to_owned());
    }
    None
}

/// Extrai os metodos e assinaturas D-Bus de uma interface especifica dentro
/// de um XML de introspeccao `org.freedesktop.DBus.Introspectable.Introspect`.
pub fn parse_introspection_methods(xml: &str, target_interface: &str) -> Vec<IntrospectedMethod> {
    let mut methods = Vec::new();
    let mut in_target_iface = false;
    let mut current_method: Option<IntrospectedMethod> = None;

    let mut rest = xml;
    while let Some(lt) = rest.find('<') {
        let after_lt = &rest[lt + 1..];
        let Some(gt) = after_lt.find('>') else {
            break;
        };
        let tag = after_lt[..gt].trim();
        rest = &after_lt[gt + 1..];

        if tag.starts_with("interface ") || tag == "interface" {
            in_target_iface = extract_xml_attr(tag, "name").as_deref() == Some(target_interface);
            current_method = None;
        } else if tag == "/interface" {
            if let Some(m) = current_method.take() {
                methods.push(m);
            }
            in_target_iface = false;
        } else if in_target_iface && (tag.starts_with("method ") || tag == "method") {
            if let Some(prev) = current_method.take() {
                methods.push(prev);
            }
            if let Some(name) = extract_xml_attr(tag, "name") {
                let method = IntrospectedMethod {
                    name,
                    arg_signatures: Vec::new(),
                    return_signatures: Vec::new(),
                };
                if tag.ends_with('/') {
                    methods.push(method);
                } else {
                    current_method = Some(method);
                }
            }
        } else if in_target_iface && tag == "/method" {
            if let Some(m) = current_method.take() {
                methods.push(m);
            }
        } else if in_target_iface && (tag.starts_with("arg ") || tag == "arg") {
            if let Some(ref mut method) = current_method {
                if let Some(type_sig) = extract_xml_attr(tag, "type") {
                    let dir = extract_xml_attr(tag, "direction");
                    match dir.as_deref() {
                        Some("out") => method.return_signatures.push(type_sig),
                        _ => method.arg_signatures.push(type_sig),
                    }
                }
            }
        }
    }

    if let Some(m) = current_method {
        methods.push(m);
    }

    methods
}

/// Compara a lista de metodos obtida via introspeccao D-Bus com o contrato canonico.
/// Retorna lista vazia quando ha paridade exata de nomes e assinaturas de entrada/saida.
pub fn diff_contracts_against_introspection(
    expected: &[MethodContract],
    actual: &[IntrospectedMethod],
) -> Vec<String> {
    let mut diffs = Vec::new();

    let expected_map: BTreeMap<&str, &MethodContract> =
        expected.iter().map(|m| (m.name, m)).collect();
    let actual_map: BTreeMap<&str, &IntrospectedMethod> =
        actual.iter().map(|m| (m.name.as_str(), m)).collect();

    for (name, exp) in &expected_map {
        match actual_map.get(name) {
            None => diffs.push(format!("metodo ausente na introspeccao: {name}")),
            Some(act) => {
                if exp.arg_signatures != act.arg_signatures {
                    diffs.push(format!(
                        "assinatura de entrada divergente em {name}: esperado {:?}, obtido {:?}",
                        exp.arg_signatures, act.arg_signatures
                    ));
                }
                if exp.return_signatures != act.return_signatures {
                    diffs.push(format!(
                        "assinatura de saida divergente em {name}: esperado {:?}, obtido {:?}",
                        exp.return_signatures, act.return_signatures
                    ));
                }
            }
        }
    }

    for name in actual_map.keys() {
        if !expected_map.contains_key(name) {
            diffs.push(format!("metodo extra nao declarado no contrato: {name}"));
        }
    }

    diffs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_contracts_are_unique_and_variant_free() {
        let daemon = daemon_method_contracts();
        assert_eq!(daemon.len(), 22);
        assert_eq!(daemon.iter().filter(|m| m.is_mutable).count(), 12);
        assert_eq!(daemon.iter().filter(|m| !m.is_mutable).count(), 10);

        let kde = kde_method_contracts();
        assert_eq!(kde.len(), 14);

        for list in [&daemon, &kde] {
            let mut seen = BTreeMap::new();
            for m in list {
                assert!(
                    seen.insert(m.name, ()).is_none(),
                    "metodo duplicado no contrato: {}",
                    m.name
                );
                for s in m.arg_signatures.iter().chain(m.return_signatures.iter()) {
                    assert!(
                        !s.contains('v'),
                        "assinatura dinamica (variant) proibida em {}: {s}",
                        m.name
                    );
                }
            }
        }

        for m in daemon.iter().filter(|m| m.is_mutable) {
            assert!(
                !m.polkit_action.is_empty(),
                "metodo mutavel sem acao Polkit: {}",
                m.name
            );
        }
    }

    #[test]
    fn parse_introspection_methods_and_diff_detect_mismatches() {
        let xml = r#"
        <node>
          <interface name="org.freedesktop.DBus.Peer">
            <method name="Ping"/>
          </interface>
          <interface name="org.example.Svc">
            <method name="Echo">
              <arg name="in_msg" type="s" direction="in"/>
              <arg name="out_msg" type="s" direction="out"/>
            </method>
          </interface>
        </node>
        "#;
        let parsed = parse_introspection_methods(xml, "org.example.Svc");
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].name, "Echo");
        assert_eq!(parsed[0].arg_signatures, vec!["s"]);
        assert_eq!(parsed[0].return_signatures, vec!["s"]);

        let contract = vec![MethodContract {
            name: "Echo",
            is_mutable: false,
            polkit_action: "",
            arg_signatures: vec![String::from("u")],
            return_signatures: vec![String::from("s")],
        }];
        let diffs = diff_contracts_against_introspection(&contract, &parsed);
        assert_eq!(diffs.len(), 1);
        assert!(diffs[0].contains("entrada divergente"));
    }
}
