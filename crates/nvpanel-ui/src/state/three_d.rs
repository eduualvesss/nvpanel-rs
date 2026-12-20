//! Metadados das variaveis 3D suportadas pelo `nvpanel-run` (Tela 8).

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreeDOptionMeta {
    pub key: &'static str,
    pub label: &'static str,
    pub description: &'static str,
    pub choices: &'static [(&'static str, &'static str)],
}

pub const THREE_D_OPTIONS: &[ThreeDOptionMeta] = &[
    ThreeDOptionMeta {
        key: "__GL_SHADER_DISK_CACHE_SIZE",
        label: "Tamanho do Cache de Shaders",
        description: "Define o limite em bytes do cache em disco OpenGL/Vulkan da NVIDIA para reduzir travamentos por compilacao de shaders.",
        choices: &[
            ("Padrao", ""),
            ("1 GB", "1073741824"),
            ("4 GB", "4294967296"),
            ("10 GB", "10737418240"),
        ],
    },
    ThreeDOptionMeta {
        key: "__GL_THREADED_OPTIMIZATIONS",
        label: "Otimizacao Multi-Thread OpenGL",
        description: "Permite que o driver NVIDIA OpenGL utilize threads auxiliares para submissao de comandos.",
        choices: &[("Padrao", ""), ("Ligado (1)", "1"), ("Desligado (0)", "0")],
    },
    ThreeDOptionMeta {
        key: "__GL_SYNC_TO_VBLANK",
        label: "Sincronizacao Vertical (OpenGL)",
        description: "Controla VSync em aplicacoes OpenGL lancadas via nvpanel-run.",
        choices: &[("Padrao", ""), ("Ligado (1)", "1"), ("Desligado (0)", "0")],
    },
    ThreeDOptionMeta {
        key: "__GL_MaxFramesAllowed",
        label: "Quadros Pre-Renderizados",
        description: "Reduz a fila de quadros (1 = menor latencia, 3 = mais estabilidade de frametime).",
        choices: &[
            ("Padrao", ""),
            ("1 (Baixa Latencia)", "1"),
            ("2", "2"),
            ("3", "3"),
            ("4", "4"),
        ],
    },
    ThreeDOptionMeta {
        key: "__GL_YIELD",
        label: "Estrategia de Espera (__GL_YIELD)",
        description: "Controla como a thread OpenGL aguarda a GPU. USLEEP reduz uso de CPU; NOTHING minimiza latencia.",
        choices: &[("Padrao", ""), ("USLEEP", "USLEEP"), ("NOTHING", "NOTHING")],
    },
    ThreeDOptionMeta {
        key: "DXVK_FRAME_RATE",
        label: "Limite de Quadros (DXVK)",
        description: "Impone teto de FPS em jogos DirectX 9/10/11 via DXVK (0 = ilimitado).",
        choices: &[
            ("Ilimitado (0)", ""),
            ("60 FPS", "60"),
            ("120 FPS", "120"),
            ("144 FPS", "144"),
            ("177 FPS", "177"),
            ("180 FPS", "180"),
        ],
    },
    ThreeDOptionMeta {
        key: "DXVK_ASYNC",
        label: "Compilacao Assincrona DXVK",
        description: "Habilita compilacao assincrona de pipelines quando suportada pelo build do DXVK instalado.",
        choices: &[("Padrao", ""), ("Ligado (1)", "1"), ("Desligado (0)", "0")],
    },
    ThreeDOptionMeta {
        key: "VKD3D_CONFIG",
        label: "Configuracao VKD3D-Proton",
        description: "Flags de runtime DirectX 12 sobre Vulkan (ex.: no_upload_hvv para estabilidade).",
        choices: &[
            ("Padrao", ""),
            ("no_upload_hvv", "no_upload_hvv"),
            ("dxr", "dxr"),
            ("dxr11", "dxr11"),
        ],
    },
    ThreeDOptionMeta {
        key: "NV_PRIME_RENDER_OFFLOAD",
        label: "Forcar GPU NVIDIA (PRIME)",
        description: "Direciona renderizacao OpenGL/Vulkan explicitamente para a GPU NVIDIA dedicada.",
        choices: &[("Padrao", ""), ("Ativo (1)", "1")],
    },
];

pub fn find_three_d_option(key: &str) -> Option<&'static ThreeDOptionMeta> {
    THREE_D_OPTIONS.iter().find(|opt| opt.key == key)
}
