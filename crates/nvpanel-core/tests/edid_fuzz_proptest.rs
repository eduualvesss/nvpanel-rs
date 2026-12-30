//! Suite deterministica de testes property-based e fuzzing para os parsers EDID,
//! calculadora CVT 1.2 e construtor DisplayID 1.2 em `nvpanel-core`.
//!
//! Executa sem dependencias externas (PRNG SplitMix64 deterministico), sem hardware
//! e em poucos milissegundos, verificando:
//! 1. Zero panicos ou overflows em fatias arbitrarias (0..=1024 bytes) e mutacoes do
//!    EDID real Philips 24M2N3200L.
//! 2. Alinhamento em blocos de 128 bytes, checksum valido (`sum % 256 == 0`) em todos
//!    os blocos e consistencia do byte de extensoes (`edid[126]`) em todo EDID gerado.
//! 3. Respeito estrito aos limites EDID (`max_v_hz`, `max_h_khz`, `max_pclk_mhz`),
//!    normalizacao de range limits degenerados e integridade dos descritores Type I.

use nvpanel_core::edid_builder::compute_native_matched_timing_params;
use nvpanel_core::{
    analyze_edid_capabilities, build_edid_with_custom_modes, compute_cvt_timing,
    compute_displayid_timing_params, compute_edid_aware_timing_preview,
    max_cvt_refresh_mhz_for_limits, parse_base_edid_range_limits, parse_edid_detailed_timings,
    CustomModeRequest, TimingStandard, MAX_EDID_CUSTOM_MODES_PER_OUTPUT,
};

const EDID_HEADER: [u8; 8] = [0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00];
const PHILIPS_EDID: &[u8] = include_bytes!("../../../tests/fixtures/philips_24m2n3200l.edid");

const ALL_TIMINGS: [TimingStandard; 4] = [
    TimingStandard::Reduced,
    TimingStandard::Full,
    TimingStandard::ReducedV2,
    TimingStandard::NativeMatched,
];

/// PRNG deterministico SplitMix64 para geracao reproduzivel de casos fuzz/property.
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn next_u8(&mut self) -> u8 {
        (self.next_u64() & 0xFF) as u8
    }

    fn range_usize(&mut self, lo: usize, hi_inclusive: usize) -> usize {
        if hi_inclusive <= lo {
            return lo;
        }
        let span = (hi_inclusive - lo) as u64 + 1;
        lo + (self.next_u64() % span) as usize
    }

    fn range_u32(&mut self, lo: u32, hi_inclusive: u32) -> u32 {
        if hi_inclusive <= lo {
            return lo;
        }
        let span = u64::from(hi_inclusive - lo) + 1;
        lo + (self.next_u64() % span) as u32
    }

    fn fill_bytes(&mut self, buf: &mut [u8]) {
        for b in buf.iter_mut() {
            *b = self.next_u8();
        }
    }

    fn pick_timing(&mut self) -> TimingStandard {
        ALL_TIMINGS[(self.next_u64() as usize) % ALL_TIMINGS.len()]
    }
}

fn fix_checksum(block: &mut [u8]) {
    assert_eq!(block.len(), 128);
    let sum: u32 = block[..127].iter().map(|&b| u32::from(b)).sum();
    block[127] = ((256 - (sum % 256)) % 256) as u8;
}

fn assert_all_edid_blocks_valid(edid: &[u8]) {
    assert!(
        edid.len() >= 128 && edid.len().is_multiple_of(128),
        "EDID deve ser multiplo de 128 bytes, obteve {}",
        edid.len()
    );
    let blocks = edid.len() / 128;
    assert_eq!(
        usize::from(edid[126]),
        blocks - 1,
        "byte edid[126] ({}) diverge do numero de blocos de extensao ({})",
        edid[126],
        blocks - 1
    );
    let (blocks, _) = edid.as_chunks::<128>();
    for (idx, block) in blocks.iter().enumerate() {
        let sum: u32 = block.iter().map(|&b| u32::from(b)).sum();
        assert_eq!(
            sum % 256,
            0,
            "checksum invalido no bloco EDID {idx} (sum % 256 = {})",
            sum % 256
        );
    }
}

fn assert_displayid_block_valid(did: &[u8], expected_modes: usize, max_v_hz: Option<u32>) {
    assert_eq!(did.len(), 128);
    assert_eq!(did[0], 0x70, "tag DisplayID esperada 0x70");
    assert_eq!(did[1], 0x12, "versao DisplayID esperada 1.2 (0x12)");
    let data_bytes = expected_modes * 20;
    assert_eq!(usize::from(did[2]), 3 + data_bytes);
    assert_eq!(did[5], 0x03, "tag Type I Detailed Timing esperada 0x03");
    assert_eq!(usize::from(did[7]), data_bytes);

    let inner_end = 5 + usize::from(did[2]);
    let inner_sum: u32 = did[1..=inner_end].iter().map(|&b| u32::from(b)).sum();
    assert_eq!(inner_sum % 256, 0, "checksum interno DisplayID invalido");

    for idx in 0..expected_modes {
        let off = 8 + idx * 20;
        let desc = &did[off..off + 20];
        let pclk_10khz =
            u32::from(desc[0]) | (u32::from(desc[1]) << 8) | (u32::from(desc[2]) << 16);
        let pclk_10khz = pclk_10khz + 1;
        let h_active = u32::from(u16::from_le_bytes([desc[4], desc[5]])) + 1;
        let h_blank = u32::from(u16::from_le_bytes([desc[6], desc[7]])) + 1;
        let h_fp = u32::from(u16::from_le_bytes([desc[8], desc[9]]) & 0x7FFF) + 1;
        let h_sync = u32::from(u16::from_le_bytes([desc[10], desc[11]])) + 1;
        let v_active = u32::from(u16::from_le_bytes([desc[12], desc[13]])) + 1;
        let v_blank = u32::from(u16::from_le_bytes([desc[14], desc[15]])) + 1;
        let v_fp = u32::from(u16::from_le_bytes([desc[16], desc[17]]) & 0x7FFF) + 1;
        let v_sync = u32::from(u16::from_le_bytes([desc[18], desc[19]])) + 1;

        assert!(
            h_fp + h_sync < h_blank,
            "desc {idx}: h_fp({h_fp}) + h_sync({h_sync}) >= h_blank({h_blank})"
        );
        assert!(
            v_fp + v_sync < v_blank,
            "desc {idx}: v_fp({v_fp}) + v_sync({v_sync}) >= v_blank({v_blank})"
        );

        if let Some(limit_v) = max_v_hz.filter(|&v| v > 0) {
            let h_total = u128::from(h_active + h_blank);
            let v_total = u128::from(v_active + v_blank);
            let actual_hz_num = u128::from(pclk_10khz) * 10_000;
            let limit_num = u128::from(limit_v) * h_total * v_total;
            assert!(
                actual_hz_num <= limit_num,
                "desc {idx}: refresh real excede max_v_hz={limit_v} (pclk_10khz={pclk_10khz}, {h_active}+{h_blank} x {v_active}+{v_blank})"
            );
        }
    }
}

fn make_base_edid_with_range(
    offset_flags: u8,
    min_v: u8,
    max_v: u8,
    min_h: u8,
    max_h: u8,
    max_pclk_div10: u8,
) -> Vec<u8> {
    let mut edid = PHILIPS_EDID.to_vec();
    // Substitui o descritor 0xFD existente no bloco 0.
    for start in [54usize, 72, 90, 108] {
        if edid[start..start + 4] == [0x00, 0x00, 0x00, 0xFD] {
            edid[start + 4] = offset_flags;
            edid[start + 5] = min_v;
            edid[start + 6] = max_v;
            edid[start + 7] = min_h;
            edid[start + 8] = max_h;
            edid[start + 9] = max_pclk_div10;
            break;
        }
    }
    fix_checksum(&mut edid[..128]);
    edid
}

#[test]
fn fuzz_arbitrary_byte_slices_0_to_1024_never_panic() {
    let mut rng = Rng::new(0xED1D_0001);
    let sample_mode = CustomModeRequest {
        output_name: String::from("DP-1"),
        width: 1280,
        height: 1080,
        refresh_mhz: 144_000,
        timing: TimingStandard::NativeMatched,
    };

    // Tamanhos criticos exatos (0, 1, 7, 8, 54, 127, 128, 129, 255, 256, 384, 512, 1024)
    // mais centenas de fatias arbitrarias (com e sem cabecalho EDID valido).
    let fixed_sizes = [
        0usize, 1, 7, 8, 17, 38, 54, 72, 126, 127, 128, 129, 255, 256, 384, 512, 1024,
    ];
    for &len in &fixed_sizes {
        for variant in 0..4 {
            let mut blob = vec![0u8; len];
            match variant {
                0 => {}
                1 => blob.fill(0xFF),
                2 => rng.fill_bytes(&mut blob),
                _ => {
                    rng.fill_bytes(&mut blob);
                    if len >= 8 {
                        blob[0..8].copy_from_slice(&EDID_HEADER);
                    }
                    if len >= 128 {
                        blob[126] = rng.next_u8();
                    }
                }
            }

            let _ = parse_base_edid_range_limits(&blob);
            let _ = parse_edid_detailed_timings(&blob);
            let _ = analyze_edid_capabilities(&blob);
            let _ = compute_native_matched_timing_params(&blob, 1280, 1080, 144_000, Some(180));
            let _ = compute_edid_aware_timing_preview(
                Some(&blob),
                1280,
                1080,
                144_000,
                TimingStandard::NativeMatched,
            );
            if let Ok(built) =
                build_edid_with_custom_modes(&blob, std::slice::from_ref(&sample_mode))
            {
                assert_all_edid_blocks_valid(&built);
                let max_v = parse_base_edid_range_limits(&blob)
                    .map(|l| l.max_v_hz)
                    .filter(|&v| v > 0);
                assert_displayid_block_valid(&built[built.len() - 128..], 1, max_v);
            }
        }
    }

    for iter in 0..1000 {
        let len = if iter % 3 == 0 {
            rng.range_usize(1, 8) * 128
        } else {
            rng.range_usize(0, 1024)
        };
        let mut blob = vec![0u8; len];
        rng.fill_bytes(&mut blob);
        // Metade recebe cabecalho valido e blocos com extensoes CTA-861 mutadas.
        if len >= 8 && iter % 2 == 0 {
            blob[0..8].copy_from_slice(&EDID_HEADER);
        }
        if len >= 256 && iter % 4 == 0 {
            blob[128] = 0x02; // CTA-861 tag com offsets/VDBs aleatorios
        }

        let _ = parse_base_edid_range_limits(&blob);
        let _ = parse_edid_detailed_timings(&blob);
        let _ = analyze_edid_capabilities(&blob);

        let w = rng.range_u32(0, 16_000);
        let h = rng.range_u32(0, 9_000);
        let r = rng.range_u32(0, 600_000);
        let _ = compute_native_matched_timing_params(&blob, w, h, r, Some(rng.range_u32(0, 500)));

        if let Ok(built) = build_edid_with_custom_modes(&blob, std::slice::from_ref(&sample_mode)) {
            assert_all_edid_blocks_valid(&built);
        }
    }
}

#[test]
fn fuzz_malformed_extension_counts_and_corrupt_checksums_are_rejected_cleanly() {
    // 1. `base_edid` com checksum corrompido no bloco de extensao CTA-861 (bloco 1)
    //    nao pode gerar um EDID de saida com bloco intermediario invalido.
    let mut bad_ext_cksum = PHILIPS_EDID.to_vec();
    bad_ext_cksum[255] ^= 0x55;
    let mode = CustomModeRequest {
        output_name: String::from("DP-1"),
        width: 1280,
        height: 1080,
        refresh_mhz: 144_000,
        timing: TimingStandard::ReducedV2,
    };
    assert!(
        build_edid_with_custom_modes(&bad_ext_cksum, std::slice::from_ref(&mode)).is_err(),
        "EDID base com checksum invalido no bloco de extensao deve ser rejeitado"
    );
    assert!(
        build_edid_with_custom_modes(&bad_ext_cksum, &[]).is_err(),
        "EDID base com checksum invalido deve ser rejeitado mesmo com lista de modos vazia"
    );

    // 2. `base_edid` com `edid[126]` divergente do numero real de blocos.
    for bogus_ext_count in [0u8, 2, 5, 127, 254, 255] {
        let mut bad_ext = PHILIPS_EDID.to_vec();
        bad_ext[126] = bogus_ext_count;
        fix_checksum(&mut bad_ext[..128]);

        // Parsers de leitura nao entram em panico com contagem divergente.
        let _ = parse_base_edid_range_limits(&bad_ext);
        let _ = parse_edid_detailed_timings(&bad_ext);
        let _ = analyze_edid_capabilities(&bad_ext);

        // Builder rejeita inconsistencia estrutural no EDID base.
        assert!(
            build_edid_with_custom_modes(&bad_ext, std::slice::from_ref(&mode)).is_err(),
            "edid[126]={bogus_ext_count} divergente de len=256 deve ser rejeitado"
        );
        assert!(
            build_edid_with_custom_modes(&bad_ext, &[]).is_err(),
            "edid[126]={bogus_ext_count} divergente de len=256 deve ser rejeitado com modes=[]"
        );
    }

    // 3. EDID com 256 blocos (ext_count=255) nao pode aceitar extensao adicional (overflow de u8).
    let mut max_blocks = vec![0u8; 256 * 128];
    max_blocks[..128].copy_from_slice(&PHILIPS_EDID[..128]);
    max_blocks[126] = 255;
    fix_checksum(&mut max_blocks[..128]);
    for blk in 1..256 {
        fix_checksum(&mut max_blocks[blk * 128..(blk + 1) * 128]);
    }
    assert!(build_edid_with_custom_modes(&max_blocks, &[mode]).is_err());
}

#[test]
fn property_degenerate_range_limits_zero_255_and_equal_bounds() {
    let cases = [
        // (offset_flags, min_v, max_v, min_h, max_h, max_pclk_div10)
        (0x00, 0, 0, 0, 0, 0),
        (0x00, 48, 180, 200, 200, 60),
        (0x00, 48, 180, 30, 30, 60),
        (0x00, 48, 180, 15, 15, 60),
        (0x00, 60, 60, 255, 255, 255),
        (0x0F, 255, 255, 255, 255, 255),
        (0x0C, 48, 180, 10, 10, 60), // min_h=265, max_h=265 (degenerado com offset bit)
        (0x00, 200, 50, 220, 30, 10), // invertido (min > max)
        (0x00, 1, 1, 1, 1, 1),
    ];

    let req = CustomModeRequest {
        output_name: String::from("DP-1"),
        width: 1280,
        height: 720,
        refresh_mhz: 60_000,
        timing: TimingStandard::ReducedV2,
    };

    for (flags, min_v, max_v, min_h, max_h, pclk10) in cases {
        let base = make_base_edid_with_range(flags, min_v, max_v, min_h, max_h, pclk10);
        let parsed = parse_base_edid_range_limits(&base);
        if max_v == 0 && max_h == 0 && pclk10 == 0 && (flags & 0x0A) == 0 {
            assert!(parsed.is_none());
        } else {
            assert!(parsed.is_some());
        }

        if let Ok(built) = build_edid_with_custom_modes(&base, std::slice::from_ref(&req)) {
            assert_all_edid_blocks_valid(&built);
            let orig_min_h = u32::from(min_h) + if (flags & 0x04) != 0 { 255 } else { 0 };
            let orig_max_h = u32::from(max_h) + if (flags & 0x08) != 0 { 255 } else { 0 };
            if orig_min_h > 0 && orig_min_h == orig_max_h && orig_max_h > 30 {
                let norm = parse_base_edid_range_limits(&built).unwrap();
                assert_eq!(norm.min_h_khz, 30);
                assert_eq!(norm.max_h_khz, orig_max_h);
            }
            let max_v_opt = parsed.map(|l| l.max_v_hz).filter(|&v| v > 0);
            assert_displayid_block_valid(&built[built.len() - 128..], 1, max_v_opt);
        }
    }
}

#[test]
fn property_randomized_custom_modes_produce_valid_edids_and_respect_limits() {
    let mut rng = Rng::new(0xC0DE_5EED);
    let base = PHILIPS_EDID;
    let base_limits = parse_base_edid_range_limits(base).unwrap();
    assert_eq!(base_limits.max_v_hz, 180);

    for _ in 0..400 {
        let count = rng.range_usize(0, MAX_EDID_CUSTOM_MODES_PER_OUTPUT + 1);
        let mut modes = Vec::with_capacity(count);
        for _ in 0..count {
            let width = rng.range_u32(320, 7680);
            let height = rng.range_u32(240, 4320);
            let refresh_mhz = rng.range_u32(24_000, 360_000);
            let timing = rng.pick_timing();
            modes.push(CustomModeRequest {
                output_name: String::from("DP-1"),
                width,
                height,
                refresh_mhz,
                timing,
            });
        }

        match build_edid_with_custom_modes(base, &modes) {
            Ok(out) => {
                assert!(modes.len() <= MAX_EDID_CUSTOM_MODES_PER_OUTPUT);
                assert_all_edid_blocks_valid(&out);
                if modes.is_empty() {
                    assert_eq!(out.as_slice(), base);
                } else {
                    assert_eq!(out.len(), base.len() + 128);
                    assert_displayid_block_valid(
                        &out[base.len()..],
                        modes.len(),
                        Some(base_limits.max_v_hz),
                    );
                }
            }
            Err(_) => {
                // Erro esperado quando count > MAX_EDID_CUSTOM_MODES_PER_OUTPUT ou limites DisplayID
                // (24-bit pixel clock / 15-bit front porch / u16 blanking) sao excedidos.
            }
        }
    }
}

#[test]
fn property_native_matched_rejects_invalid_inputs_and_never_truncates_hfreq() {
    // Entradas invalidas (width=0/1, height=0/1, refresh=0/u32::MAX) nao podem gerar timing valido
    // nem sofrer truncamento silencioso de `h_freq_hz as u32`.
    for (w, h, r) in [
        (0u32, 0u32, 0u32),
        (1, 1, u32::MAX),
        (1, 1, 60_000),
        (319, 240, 60_000),
        (320, 239, 60_000),
        (1280, 720, 23_999),
        (1280, 720, 540_001),
    ] {
        assert!(
            compute_native_matched_timing_params(PHILIPS_EDID, w, h, r, None).is_none(),
            "compute_native_matched_timing_params deve rejeitar entrada fora de faixa ({w}x{h}@{r})"
        );
    }

    // Mutacoes aleatorias no EDID real Philips 24M2N3200L nunca causam panico.
    let mut rng = Rng::new(0xFA11_CAFE);
    for _ in 0..300 {
        let mut mutated = PHILIPS_EDID.to_vec();
        let flips = rng.range_usize(1, 16);
        for _ in 0..flips {
            let idx = rng.range_usize(0, mutated.len() - 1);
            mutated[idx] ^= rng.next_u8().max(1);
        }
        let _ = parse_base_edid_range_limits(&mutated);
        let _ = parse_edid_detailed_timings(&mutated);
        let _ = analyze_edid_capabilities(&mutated);
        let _ = compute_native_matched_timing_params(&mutated, 1280, 1080, 144_000, Some(180));
    }
}

#[test]
fn property_cvt_and_displayid_timings_respect_limits_across_all_standards() {
    let mut rng = Rng::new(0x0C77_1234);

    for _ in 0..500 {
        let width = rng.range_u32(320, 7680);
        let height = rng.range_u32(240, 4320);
        let refresh_mhz = rng.range_u32(24_000, 540_000);
        let timing = rng.pick_timing();

        if let Ok(preview) = compute_cvt_timing(width, height, refresh_mhz, timing) {
            assert_eq!(preview.h_total, width + preview.h_blank);
            assert_eq!(preview.v_total, height + preview.v_blank);
            assert!(preview.pixel_clock_khz > 0);
            assert!(preview.horizontal_freq_hz > 0);
            assert!(preview.actual_refresh_mhz > 0);
            assert!(preview.bandwidth_rgb10_mbps >= preview.bandwidth_rgb8_mbps);
        }

        let max_v = Some(rng.range_u32(24, 360));
        if let Ok(params) =
            compute_displayid_timing_params(width, height, refresh_mhz, timing, max_v)
        {
            assert!(params.pixel_clock_10khz > 0 && params.pixel_clock_10khz <= 0x00FF_FFFF);
            assert!(
                u32::from(params.h_front_porch) + u32::from(params.h_sync)
                    < u32::from(params.h_blank),
                "h_fp + h_sync >= h_blank para {width}x{height}@{refresh_mhz} ({timing:?})"
            );
            assert!(
                u32::from(params.v_front_porch) + u32::from(params.v_sync)
                    < u32::from(params.v_blank),
                "v_fp + v_sync >= v_blank para {width}x{height}@{refresh_mhz} ({timing:?})"
            );
        }
    }

    // `max_cvt_refresh_mhz_for_limits` deve sempre retornar uma taxa que respeita todos os limites.
    for _ in 0..200 {
        let width = rng.range_u32(640, 3840);
        let height = rng.range_u32(480, 2160);
        let timing = rng.pick_timing();
        let max_h = rng.range_u32(30_000, 300_000);
        let max_v = rng.range_u32(24, 360);
        let max_pclk = u64::from(rng.range_u32(50_000, 1_200_000));

        if let Some(best_mhz) =
            max_cvt_refresh_mhz_for_limits(width, height, timing, max_h, max_v, max_pclk)
        {
            assert!(best_mhz <= max_v * 1000);
            let preview = compute_cvt_timing(width, height, best_mhz, timing).unwrap();
            assert!(preview.horizontal_freq_hz <= max_h);
            assert!(preview.pixel_clock_khz <= max_pclk);
        }
    }
}
