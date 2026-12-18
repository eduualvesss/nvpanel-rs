# Incremento 6 (Fase 2B): Documentacao consolidada, headers MIT 580.196.11, `nvpanel-nvkms` e integracao `nvpanel-kde`

- **Data:** 2026-12-18 15:05

Conclusao da Fase 2B do `nvpanel-rs`: atualizacao da documentacao de contexto e arquitetura, vendorizacao minima dos headers MIT do driver `580.196.11`, implementacao completa do crate `nvpanel-nvkms` com `bindgen` e trava estrita de ABI, integracao de `RealNvkmsBackend::probe_or_fallback()` no `nvpanel-kde` e ordenacao numerica dos modos no `nvpanel-cli display list`.

## 1. Arquivos criados e alterados

### Documentacao e licenca
- `LICENSE-NVIDIA-MIT` (criado): copia fiel de `/tmp/nv-open-580.196.11/COPYING` preservando a licenca MIT dos headers NVIDIA.
- `docs/arquitetura_nvpanel_rs_v2.md` (criado): arquitetura consolidada incorporando Polkit fail-closed (3 acoes), fronteira de perfis no `ProfileStore`, invariante `zbus 6.7` (`zruntime`) vs `tokio::runtime::Handle`, resultados empiricos da Fase 0, CVT-RB condicional na Fase 4, arquitetura do `nvpanel-nvkms` e roadmap sincronizado.
- `docs/CONTEXTO_PROJETO.md` (atualizado): memoria tecnica sincronizada com as Fases 0, 1A, 1B, 2A e 2B concluidas e proximos passos (2C, 3 e 4).

### Headers MIT vendorizados (`580.196.11`)
Extraidos de `NVIDIA/open-gpu-kernel-modules`, tag `580.196.11`, commit `853787f5371efe9ddcaf02b139e68b5032045d7d` (subconjunto minimo verificado via `clang 23.1.7 -fsyntax-only`, sem depender de `/usr/src` ou `/tmp` em builds futuros):
- `headers/nvidia-580.196.11/VERSION.txt`
- `headers/nvidia-580.196.11/nvkms-ioctl.h`
- `headers/nvidia-580.196.11/nvkms-api.h`
- `headers/nvidia-580.196.11/nvkms-api-types.h`
- `headers/nvidia-580.196.11/nvkms-format.h`
- `headers/nvidia-580.196.11/nv_mig_types.h`
- `headers/nvidia-580.196.11/nv_dpy_id.h`
- `headers/nvidia-580.196.11/nv_common_utils.h`
- `headers/nvidia-580.196.11/nv_mode_timings.h`
- `headers/nvidia-580.196.11/nvtypes.h`
- `headers/nvidia-580.196.11/nvlimits.h`
- `headers/nvidia-580.196.11/nvmisc.h`
- `headers/nvidia-580.196.11/nvgputypes.h`
- `headers/nvidia-580.196.11/cpuopsys.h`

### Workspace e crate `nvpanel-nvkms`
- `Cargo.toml` (alterado): adicionados `libc = "0.2"` e `bindgen = "0.71"` em `[workspace.dependencies]`; preservados `iced` e `repository`.
- `Cargo.lock` (atualizado): dependencias de build do `bindgen 0.71.1`.
- `crates/nvpanel-nvkms/Cargo.toml` (alterado): dependencias `libc`, `thiserror`, `tracing` e build-dependency `bindgen`.
- `crates/nvpanel-nvkms/wrapper.h` (criado): inclui `<sys/ioctl.h>`, `nvkms-ioctl.h`, `nvkms-api.h` e avalia `NVPANEL_NVKMS_IOCTL_IOWR = NVKMS_IOCTL_IOWR`.
- `crates/nvpanel-nvkms/build.rs` (criado): gera `nvkms_bindings.rs` via `bindgen` com allowlist limpa, le `NVIDIA_VERSION` de `headers/nvidia-580.196.11/VERSION.txt` expondo `NVKMS_HEADER_VERSION` via `cargo:rustc-env`, e emite `cargo:rerun-if-changed` para `wrapper.h` e todos os arquivos em `headers/nvidia-580.196.11/`.
- `crates/nvpanel-nvkms/src/error.rs` (criado): enum `NvkmsError`.
- `crates/nvpanel-nvkms/src/abi.rs` (criado): `NVKMS_HEADER_VERSION`, `parse_nvidia_version_file`, `read_active_driver_version`, `verify_driver_abi`, `encode_build_version_string` (sem parametros externos), `parse_gpu_information_minor` e `discover_rm_device_ids`.
- `crates/nvpanel-nvkms/src/ioctl.rs` (criado): `zeroed_box` (alocacao zerada no heap para structs grandes como `NvKmsQueryDpyDynamicDataParams`), trait `NvkmsTransport: Send + Sync`, `RealNvkmsDevice` (verificando ABI antes de abrir `/dev/nvidia-modeset` e tratando `EINTR`) e guard RAII `DeviceGuard` chamando `NVKMS_IOCTL_FREE_DEVICE` no `Drop`.
- `crates/nvpanel-nvkms/src/client.rs` (criado): `NvkmsAbiState`, `NvkmsCapabilities`, `NvkmsProbeResult`, `ColorRange`, `ColorSpace`, `NvkmsDisplayInfo`, `NvkmsClient` (`open`, `probe`, `capabilities`, `with_transport`, `list_displays`, `get_digital_vibrance`, `set_digital_vibrance`) e suite de testes com `MockNvkmsTransport` (alem de smoke test somente leitura marcado `#[ignore]`).
- `crates/nvpanel-nvkms/src/lib.rs` (alterado): modulo `ffi`, re-exports publicos e testes de layout FFI.

### Integracao `nvpanel-kde` e melhoria na `nvpanel-cli`
- `crates/nvpanel-kde/Cargo.toml` (alterado): adicionada dependencia `nvpanel-nvkms.workspace = true`.
- `crates/nvpanel-kde/src/color.rs` (alterado): implementado `RealNvkmsBackend` (`probe_or_fallback`, `from_probe_failure`, `from_client`) implementando `VibranceBackend: Send + Sync`, com degradacao segura sem panico em `abi_mismatch` / `device_unavailable` / `alloc_failed`, leitura segura em `get_vibrance` com fallback `0` e log de aviso para saida ausente/inativa, preservando `StubNvkmsBackend` e adicionando 3 novos testes unitarios.
- `crates/nvpanel-kde/src/main.rs` (alterado): substituido `StubNvkmsBackend` por `RealNvkmsBackend::probe_or_fallback()`, registrando `abi_status` e `driver_version` via `tracing::info!` / `tracing::warn!` no startup.
- `crates/nvpanel-cli/src/display.rs` (alterado): adicionada ordenacao numerica por `mode.id.parse::<u32>()` (com fallback lexicografico) em `display list` e teste unitario `sort_display_modes_orders_numerically_with_lexicographical_fallback`.

## 2. Detalhes tecnicos confirmados nos headers e codigo-fonte `580.196.11`

- **Envelope ioctl (`nvkms-ioctl.h` e `nvidia-modeset-linux.c`)**:
  - `NVKMS_IOCTL_MAGIC = 'm'` (`0x6d`), `NVKMS_IOCTL_CMD = 0`.
  - `NvKmsIoctlParams { cmd: NvU32, size: NvU32, address: NvU64 }` com tamanho exato de `16` bytes e alinhamento `8`.
  - `NVKMS_IOCTL_IOWR = _IOWR('m', 0, struct NvKmsIoctlParams)` = `0xC0106D00` em Linux x86_64.
  - Em caso de falha logica no handler (ex: `NVKMS_ALLOC_DEVICE_STATUS_VERSION_MISMATCH`), o modulo `nvidia-modeset` copia `params.reply` de volta para userspace antes de retornar `-EPERM`; o `DeviceGuard::alloc` inspeciona `params.reply.status` mesmo quando o `ioctl` retorna erro para diagnosticar `AbiMismatch` vs `AllocDeviceFailed`.
- **`AllocDevice` e descoberta de `deviceId` (`nvkms.c`, `nvkms-rm.c`, `nvkms-kapi.c`)**:
  - `request.versionString` (32 bytes) e preenchido exclusivamente por `encode_build_version_string()` usando a constante compilada `"580.196.11"` (nunca copiada de `/proc/driver/nvidia/version`).
  - `request.deviceId.rmDeviceId` corresponde ao `deviceInstance` RM (`0..NV_MAX_DEVICES`, `NV_MAX_DEVICES = 32`), descoberto sem root via `/proc/driver/nvidia/gpus/*/information` (`Device Minor` onde `GPU Excluded: No`, com fallback `0`), e `migDevice = NO_MIG_DEVICE` (`0`).
  - `tryInferSliMosaicFromExistingDevice = 1` permite anexar-se ao `pDevEvo` ja alocado pelo `nvidia-drm` sob Wayland sem erro `BAD_REQUEST`, com `no3d = 1` e `enableConsoleHotplugHandling = 0`.
- **Digital Vibrance (`nvkms-api.h`, `nvkms-attributes.c`, `nvkms-types.h`)**:
  - `NV_KMS_DPY_ATTRIBUTE_DIGITAL_VIBRANCE = 10`, tipo `NV_KMS_ATTRIBUTE_TYPE_RANGE`, faixa oficial `NV_EVO_DVC_MIN = -1024` a `NV_EVO_DVC_MAX = 1023`, padrao `0`.
  - `SetDpyAttribute`, `GetDpyAttribute` e `GetDpyAttributeValidValues` operam para clientes userspace sem exigir modeset ownership nem privilegio root (requerendo apenas que o dpy esteja ativo).
  - Leituras diagnosticas somente leitura tambem consultam `NV_KMS_DPY_ATTRIBUTE_CURRENT_COLOR_RANGE` e `NV_KMS_DPY_ATTRIBUTE_CURRENT_COLOR_SPACE`.
- **Mapeamento de conectores NVKMS -> DRM/KScreen (`nvidia-drm-utils.c`, `nvidia-drm-connector.c`, `nvidia-drm-drv.c`)**:
  - `nvidia-drm` enumera `validDpys` em ordem crescente de bits (`FOR_ALL_DPY_IDS`) seguida por dpys dinamicos DP MST ordenados por `dpAddress`.
  - Mapeamento de prefixo DRM: `DP` + `mobileInternal=1` -> `eDP`; `DP` + `mobileInternal=0` ou `DP_SERIALIZER` -> `DP`; `HDMI` -> `HDMI-A`; `DVI_D` -> `DVI-D`; `DVI_I` -> `DVI-I`; `VGA` -> `VGA`; `LVDS` -> `LVDS`; `DSI` -> `DSI`.
  - Portas fisicas com multiplos conectores NVKMS (como DP++ com protocolos DP + TMDS na GTX 1060 e DVI-I com VGA + TMDS) compartilham `physicalIndex`; a deduplicacao pela chave `(physicalIndex, type, mobileInternal, dpAddress)` espelha `nv_drm_get_connector` e produz exatamente as 5 saidas DRM da maquina local (`DVI-D-1`, `HDMI-A-1`, `DP-1`, `DP-2`, `DP-3`, com `DP-1` conectada e `vibrance = Some(0)`, `Full`, `Rgb`), confirmadas em sonda exclusivamente somente leitura.

## 3. Validacao executada

### `cargo test --workspace`
- **Total: 76 passed, 0 failed, 1 ignored** (zero testes escrevendo em `/dev/nvidia-modeset`):
  - `nvpanel-cli`: 5 passed, 0 failed.
  - `nvpanel-core`: 15 passed, 0 failed.
  - `nvpanel-daemon`: 25 passed, 0 failed.
  - `nvpanel-kde`: 17 passed, 0 failed (14 existentes + 3 novos testes de `RealNvkmsBackend`).
  - `nvpanel-nvkms`: 14 passed, 0 failed, 1 ignored (`real_hardware_readonly_probe_smoke_test`, sonda somente leitura executavel manualmente com `--ignored`).
  - `nvpanel-ui`: 0 passed, 0 failed.

### `cargo clippy --workspace --all-targets`
- **0 warnings de codigo Rust** em todos os 6 crates.
- O warning de manifesto `unused workspace dependency nvpanel-nvkms` desapareceu.
- Restam apenas os 2 warnings esperados de manifesto no `Cargo.toml` raiz (`iced` e `workspace.package.repository`).

## 4. Confirmacao explicita das restricoes
- Nenhuma escrita ou mutacao foi executada na GPU real nem no monitor real (`SetDpyAttribute` nunca foi chamado contra `/dev/nvidia-modeset`; os testes automatizados usam `MockNvkmsTransport` e o unico smoke test contra o device real e estritamente somente leitura e marcado `#[ignore]`).
- Nenhum arquivo de sistema (`/etc`, `/usr`, `/var`, `~/.config/systemd`) foi instalado ou modificado.
- Nenhum comando `systemctl` ou `sudo` foi executado.
- Nenhum `git commit` ou `git push` foi executado.
- O campo `versionString` da ioctl `AllocDevice` nunca recebe dados de `/proc/driver/nvidia/version`; e preenchido exclusivamente pela constante compilada `NVKMS_HEADER_VERSION` (`"580.196.11"`).
- `nvpanel-daemon`, `nvpanel-ui` e `nvpanel-core` nao foram alterados, e `iced` e `repository` permanecem preservados no `Cargo.toml` raiz.
