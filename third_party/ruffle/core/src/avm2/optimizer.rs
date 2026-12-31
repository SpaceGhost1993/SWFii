mod blocks;
mod dce;
mod m155_clean;
mod nop_remover;
mod peephole;
mod type_aware;
mod wiiflash_m125_fuse;
mod wiiflash_m127_fuse;

use crate::avm2::activation::Activation;
use crate::avm2::error::Error;
use crate::avm2::method::{Method, ResolvedParamConfig};
use crate::avm2::op::Op;
use crate::avm2::verify::Exception;

use std::cell::Cell;
use std::collections::HashSet;

/// Run all the optimizer passes on the given code. This method should be
/// run regardless of whether or not the "disable AVM2 optimizer" player option
/// is on. It will not perform observable optimizations if the "disable
/// AVM2 optimizer" player option is off.
pub fn optimize<'gc>(
    activation: &mut Activation<'_, 'gc>,
    method: Method<'gc>,
    code: &mut Vec<Op<'gc>>,
    method_exceptions: &mut [Exception<'gc>],
    resolved_parameters: &[ResolvedParamConfig<'gc>],
    mut jump_targets: HashSet<usize>,
) -> Result<(), Error<'gc>> {
    // WiiFlash Mission 155.2 (H): the passes below cannot answer a refused work buffer. For the few big methods the room
    // is made sure of first: one reclaim, then Error #1000 to the game instead of the end of SWFii.
    let n = code.len();
    if n >= 512 {
        let blocks = jump_targets.len() * 2 + method_exceptions.len() * 2 + 2;
        let need = [(n + 1) * size_of::<usize>(), blocks * 64, blocks * 32];
        if !crate::wiiflash_m1552::blocks_ok(&need) {
            activation.context.renderer.wiiflash_reclaim(need[0].max(need[1]) * 2);
            if !crate::wiiflash_m1552::blocks_ok(&need) {
                crate::wiiflash_m1552::OPT_REFUSED[0].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                return Err(crate::avm2::error::make_error_1000(activation));
            }
        }
    }

    let code_slice = Cell::from_mut(code.as_mut_slice());
    let code_slice = code_slice.as_slice_of_cells();

    let sets_local_0 = determine_sets_local_0(code_slice);

    // We run the preprocess peephole before assembling blocks because it removes
    // zero-length jumps, which usually reduces the number of blocks in obfuscated code.
    peephole::preprocess_peephole(code_slice);

    type_aware::type_aware_optimize(
        activation,
        method,
        code_slice,
        method_exceptions,
        resolved_parameters,
        &mut jump_targets,
        sets_local_0,
    )?;

    peephole::postprocess_peephole(code_slice, &jump_targets);

    dce::eliminate_dead_code(code_slice, &jump_targets);

    // WiiFlash Mission 155 (D3)
    // (Mission 155.2: left out when its largest work buffer cannot be had; it only makes the code shorter)
    let room = n < 512 || crate::wiiflash_m1552::blocks_ok(&[(n + 1) * 8]);
    if !room {
        crate::wiiflash_m1552::OPT_REFUSED[1].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    if room && activation.avm2().optimizer_enabled() && crate::wiiflash_m155::fold() {
        m155_clean::clean(code_slice, method_exceptions, &mut jump_targets);
    }

    nop_remover::remove_nops(code, method_exceptions);

    // WiiFlash Mission 125 (E2): fused ops (offsets are final here; see the module)
    wiiflash_m127_fuse::fuse(code); // before M125: its compare-and-branch sequences take priority
    wiiflash_m125_fuse::fuse(code);

    #[cfg(not(target_os = "rvl-ios"))]
    m155_clean::dump(method, code);

    Ok(())
}

fn determine_sets_local_0<'gc>(ops: &[Cell<Op<'gc>>]) -> bool {
    for op in ops {
        match op.get() {
            Op::SetLocal { index }
            | Op::Kill { index }
            | Op::DecLocal { index }
            | Op::DecLocalI { index }
            | Op::IncLocal { index }
            | Op::IncLocalI { index }
                if index == 0 =>
            {
                return true;
            }
            Op::HasNext2 {
                object_register,
                index_register,
            } if object_register == 0 || index_register == 0 => {
                return true;
            }
            _ => {}
        }
    }

    false
}
