//! Regression tests for the host's 32 KiB of group-shared memory, the signedness flag of float
//! wave prefix sums, and the lane a DPP row shift reads (`dx.op.waveReadLaneAt`).

use super::tests::S_ENDPGM;
use super::{INSPECT_MODULE, Lowered, Parts, TEST_HOST_WAVE, lower, with_half_meets};
use crate::ShaderError;
use crate::native::{
    ComputeIo, HwStage, NativeProgram, ResourceType, RootParam, RootType, StageIo, UsedResource,
};
use crate::{io, ir, resource, structure};

/// The host wave size of this test's thread until dropped; also drops an inspection
/// ([`INSPECT_MODULE`]) a failed translation left.
struct HostWave(Option<u32>);

impl HostWave {
    fn set(lanes: u32) -> Self {
        HostWave(TEST_HOST_WAVE.replace(Some(lanes)))
    }
}

impl Drop for HostWave {
    fn drop(&mut self) {
        TEST_HOST_WAVE.set(self.0);
        INSPECT_MODULE.set(None);
    }
}

/// A compute program: four root constants in s0..s3, a UAV table in s4 (loaded into s[8:11]),
/// `body`, and `lds_granules` of 512 bytes of LDS.
fn program(wave64: bool, body: &[u32], threads: [u32; 3], lds_granules: u32) -> NativeProgram {
    let mut words = vec![
        0xBE85_0380, // s_mov_b32 s5, 0
        0xF408_0202,
        0xFA00_0000, // s_load_dwordx4 s[8:11], s[4:5], 0
    ];
    words.extend_from_slice(body);
    words.push(S_ENDPGM);
    NativeProgram {
        stage: HwStage::Cs,
        wave64,
        vgprs: 16,
        layout: vec![
            RootParam {
                root: RootType::Constants,
                table_offset_dwords: 0,
                sgprs: 4,
                base_register: 0,
                user_data: 0,
                slot: 0,
            },
            RootParam {
                root: RootType::Table,
                table_offset_dwords: 0,
                sgprs: 1,
                base_register: 0,
                user_data: 4,
                slot: 1,
            },
        ],
        used: vec![UsedResource {
            kind: ResourceType::Uav,
            root: RootType::Table,
            table_offset_dwords: 0,
            lower_bound: 0,
            stride: 0,
            dwords: 4,
            user_data: 4,
            slot: 1,
        }],
        io: StageIo::Cs(ComputeIo {
            rsrc2: 5 << 1 | lds_granules << 15,
            threads,
        }),
        code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
    }
}

/// `native` translated on a host of `host_wave` lanes.
fn lowered(native: &NativeProgram, host_wave: u32) -> Result<Lowered, ShaderError> {
    let _host = HostWave::set(host_wave);
    let p = ir::build(&native.code, native.wave64, native.vgprs).expect("ir");
    let st = structure::structure(&p).expect("structure");
    let io = io::raise(&p, native).expect("io");
    let res = resource::track(&p, &native.layout, native.stage, Some(&st)).expect("resources");
    lower(&Parts {
        native,
        p: &p,
        st: &st,
        io: &io,
        res: &res,
        inputs: vec![],
        outputs: vec![],
        prims: vec![],
        mesh_stride: 0,
    })
}

/// Checks `lowered` with the DXIL validator, where it loads.
fn validate(lowered: &Lowered) {
    #[cfg(windows)]
    match crate::emit::validator::Validator::load(
        crate::emit::validator::Validator::default_path().as_deref(),
    ) {
        Ok(mut v) => v.validate(&mut lowered.dxil.clone()).expect("DXIL validation"),
        Err(e) => eprintln!("DXIL validator unavailable: {e}"),
    }
    #[cfg(not(windows))]
    let _ = lowered;
}

const fn sop1(sdst: u8, op: u8, ssrc0: u8) -> u32 {
    0xBE80_0000 | (sdst as u32) << 16 | (op as u32) << 8 | ssrc0 as u32
}

const fn vop1(vdst: u8, op: u8, src0: u16) -> u32 {
    (0x3F << 25) | (vdst as u32) << 17 | (op as u32) << 9 | (src0 as u32 & 0x1FF)
}

const fn vop2(vdst: u8, op: u8, src0: u16, vsrc1: u8) -> u32 {
    (op as u32) << 25 | (vdst as u32) << 17 | (vsrc1 as u32) << 9 | (src0 as u32 & 0x1FF)
}

/// The DPP word of a row operation on `vsrc0`: every row and bank, no bound control.
const fn dpp16(vsrc0: u8, ctrl: u16) -> u32 {
    0xF << 28 | 0xF << 24 | (ctrl as u32) << 8 | vsrc0 as u32
}

const fn vop3(vdst: u8, op: u16, src0: u16, src1: u16, src2: u16) -> [u32; 2] {
    [
        0xD400_0000 | (op as u32) << 16 | vdst as u32,
        (src0 as u32 & 0x1FF) | ((src1 as u32 & 0x1FF) << 9) | ((src2 as u32 & 0x1FF) << 18),
    ]
}

/// Program LDS of the whole 32 KiB fits only with nothing of ours past it: what does not fit
/// is refused, with or without the console waves' meetings (a TGSM array past 32 KiB fails the
/// host's pipeline creation).
#[test]
fn lds_past_the_hosts_32_kib_is_refused_without_meetings_too() {
    let body = [
        0x3402_0082, // v_lshlrev_b32 v1, 2, v0
        0xD760_0006,
        0x0001_0100, // v_readlane_b32 s6, v0, 0 (lanes of the console wave)
        0x4A04_0006, // v_add_nc_u32 v2, s6, v0
        0xD834_0000,
        0x0000_0201, // ds_write_b32 v1, v2
        0xBF8C_C07F, // s_waitcnt lgkmcnt(0)
        0xD8D8_0000,
        0x0300_0001, // ds_read_b32 v3, v1
        0xBF8C_C07F, // s_waitcnt lgkmcnt(0)
        0xE070_0000,
        0x8002_0300, // buffer_store_dword v3, off, s[8:11], 0
    ];
    let refused = |r: Result<Lowered, ShaderError>| {
        matches!(r, Err(ShaderError::Unsupported { what: "LDS past the host's 32 KiB", .. }))
    };

    // All 32 KiB (64 granules: 8192 dwords) in waves of 64 on 64 lanes: nothing past it.
    INSPECT_MODULE.set(Some(|m| {
        assert_eq!(m.tgsm_array_len(), Some(super::HOST_LDS_DWORDS));
    }));
    let full = lowered(&program(true, &body, [128, 1, 1], 64), 64).expect("32 KiB of LDS");
    assert!(INSPECT_MODULE.get().is_none(), "the module was inspected");
    assert_eq!(full.wave_size, Some(64));
    validate(&full);

    // The program's own LDS past 32 KiB, no meetings.
    assert!(refused(lowered(&program(true, &body, [128, 1, 1], 65), 64)));

    // A console wave64 group of one wave on 32 lanes: no meetings (`pairs`), but the halves'
    // order dword and the exchange dwords go past the program's 32 KiB.
    let halves = program(true, &body, [64, 1, 1], 64);
    assert!(refused(lowered(&halves, 32)));
    // With half meets too, refused before the meet table is zeroed.
    assert!(refused(with_half_meets(|| lowered(&halves, 32))));
}

/// A console wave32 inclusive scan of `op` (`v_add_f32` / `v_add_nc_u32`) over v0: DPP row
/// shifts, then lane 15 added into the upper row.
fn inclusive_scan(op: u8, float: bool) -> Vec<u32> {
    let mut body = Vec::new();
    if float {
        body.push(vop1(0, 0x06, 256)); // v_cvt_f32_u32 v0, v0
    }
    body.push(sop1(12, 0x3D, 193)); // s_or_saveexec_b32 s12, -1
    body.extend(vop3(1, 0x101, 128, 256, 12)); // v_cndmask_b32 v1, 0, v0, s12
    for shift in [1u16, 2, 4, 8] {
        body.push(vop2(1, op, 0xFA, 1)); // v1 = v1 (row_shr:shift) + v1
        body.push(dpp16(1, 0x110 + shift));
    }
    body.extend(vop3(13, 0x360, 257, 128 + 15, 0)); // v_readlane_b32 s13, v1, 15
    body.push(sop1(126, 0x03, 255)); // s_mov_b32 exec_lo, 0xFFFF_0000
    body.push(0xFFFF_0000);
    body.push(vop2(1, op, 13, 1)); // v1 = s13 + v1
    body.push(sop1(126, 0x03, 12)); // s_mov_b32 exec_lo, s12
    body.extend([
        0xE070_0000,
        0x8002_0100, // buffer_store_dword v1, off, s[8:11], 0
    ]);
    body
}

/// `dx.op.wavePrefixOp`'s last operand is its signedness: 0 for a float sum (DXIL), 1 for an
/// unsigned one; the inclusive float sum adds the lane's own value as a float.
#[test]
fn float_inclusive_wave_prefix_sum_passes_signed_flag_and_fadd() {
    INSPECT_MODULE.set(Some(|m| {
        let prefixes: Vec<_> = m.call_args("dx.op.wavePrefixOp.f32").collect();
        assert_eq!(prefixes.len(), 1, "one float prefix sum");
        assert_eq!(m.int_value(prefixes[0][2]), Some(0), "the prefix op is a sum");
        assert_eq!(m.int_value(prefixes[0][3]), Some(0), "a float prefix sum is signed");
        assert!(
            m.has_float_add_of_call("dx.op.wavePrefixOp.f32"),
            "the inclusive float prefix sum adds the lane's value as a float"
        );
    }));
    let float = lowered(&program(false, &inclusive_scan(0x03, true), [32, 1, 1], 0), 32)
        .expect("float inclusive prefix sum");
    assert!(INSPECT_MODULE.get().is_none(), "the module was inspected");
    validate(&float);

    INSPECT_MODULE.set(Some(|m| {
        let prefixes: Vec<_> = m.call_args("dx.op.wavePrefixOp.i32").collect();
        assert_eq!(prefixes.len(), 1, "one integer prefix sum");
        assert_eq!(m.int_value(prefixes[0][2]), Some(0), "the prefix op is a sum");
        assert_eq!(m.int_value(prefixes[0][3]), Some(1), "an integer prefix sum is unsigned");
    }));
    let int = lowered(&program(false, &inclusive_scan(0x25, false), [32, 1, 1], 0), 32)
        .expect("integer inclusive prefix sum");
    assert!(INSPECT_MODULE.get().is_none(), "the module was inspected");
    validate(&int);
}

/// A row shift's source past its row (past the wave at its ends) is not given to
/// `dx.op.waveReadLaneAt`: such a lane reads its own lane.
#[test]
fn dpp_row_shifts_clamp_lane_index_before_wave_read_lane_at() {
    let mut body = Vec::new();
    body.extend([vop2(1, 0x25, 0xFA, 0), dpp16(0, 0x101)]); // v_add_nc_u32 v1, v0, v0 row_shl:1
    body.extend([vop2(2, 0x25, 0xFA, 1), dpp16(1, 0x111)]); // v_add_nc_u32 v2, v1, v1 row_shr:1
    body.extend([
        0xE070_0000,
        0x8002_0200, // buffer_store_dword v2, off, s[8:11], 0
    ]);
    INSPECT_MODULE.set(Some(|m| {
        let reads: Vec<_> = m.call_args("dx.op.waveReadLaneAt.i32").collect();
        assert_eq!(reads.len(), 2, "a lane read per row shift");
        for args in reads {
            assert!(
                m.is_select_lane_clamp(args[2]),
                "a row shift's lane is select(in row, source, own lane)"
            );
        }
    }));
    let shifts = lowered(&program(false, &body, [32, 1, 1], 0), 32).expect("DPP row shifts");
    assert!(INSPECT_MODULE.get().is_none(), "the module was inspected");
    validate(&shifts);
}
