"""Mission 99 AVM1 stack fixtures (original, CC0): deep ActionScript recursion, for the player-stack size and the M99
native stack guard.

stack_m99.swf      SWF 8, no ScriptLimits (Flash default: 256 levels; Ruffle 255).
  frame 1: rec(n) = n < 1 ? 0 : rec(n - 1) + 1          trace "D1 250"   (250 levels of plain function calls)
  frame 2: o.f(n) via this.f (CallMethod)               trace "D2 250"
  frame 3: rec(400): over the recursion limit -> "255 levels of function recursion were exceeded" and, as in Flash,
           no more actions of this movie run (so frame 4's "D4 alive" is never traced; M98 and M99 alike)
stack_deep_m99.swf SWF 8 with ScriptLimits max recursion 20000 (the SWF raises the limit itself).
  frame 1: trace "E1 " + rec(3000)  (3,000 levels: about 6 MiB of Wii stack at ~2 KiB per level, more than any player
           stack). Frozen M98 on PC: "thread 'ruffle' has overflowed its stack" (process killed) at 4 MiB and at 1 MiB;
           on the Wii there is no guard page, so the heap below the stack would be overwritten silently.
           M99: the native stack guard stops the call chain with the recursion-limit error; the player keeps running.
"""
import importlib.util
import struct
import sys
from pathlib import Path

here = Path(__file__).resolve().parent
proj = here.parents[1]
sys.path.insert(0, str(proj / 'tools'))
import swfgen as S  # noqa: E402

_spec = importlib.util.spec_from_file_location('avm1i', here / 'gen_avm1_interactive.py')
I = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(I)
Asm = I.Asm


def rec_body():
    b = Asm()
    b.push('n').getvar().push(1).less2().not_().if_('L')
    b.push(0).ret()
    b.label('L')
    b.push('n').getvar().push(1).sub().push(1).push('rec').call().push(1).add2().ret()
    return b


def method_body():
    b = Asm()
    b.push('n').getvar().push(1).less2().not_().if_('L')
    b.push(0).ret()
    b.label('L')
    b.push('n').getvar().push(1).sub().push(1).push('this').getvar().push('f').callmethod().push(1).add2().ret()
    return b


def trace_call(a, label, n):
    a.push(label).push(n).push(1).push('rec').call().add2().trace()


def build_default():
    t = b''
    a = Asm().function('rec', ['n'], rec_body())
    trace_call(a, 'D1 ', 250)
    t += I.do_action(a) + S.tag(1, b'')
    a = Asm()
    a.push('o').push(0).push('Object').new_object().setvar()
    a.push('o').getvar().push('f').function('', ['n'], method_body()).setmember()
    a.push('D2 ').push(250).push(1).push('o').getvar().push('f').callmethod().add2().trace()
    t += I.do_action(a) + S.tag(1, b'')
    a = Asm()
    trace_call(a, 'D3 ', 400)
    t += I.do_action(a) + S.tag(1, b'')
    a = Asm().push('D4 alive').trace().stop()
    t += I.do_action(a) + S.tag(1, b'')
    return S.swf(8, 100, 100, 30, 4, t)


def build_deep():
    t = S.tag(65, struct.pack('<HH', 20000, 60))  # ScriptLimits: max recursion 20000, timeout 60 s
    a = Asm().function('rec', ['n'], rec_body())
    trace_call(a, 'E1 ', 3000)
    t += I.do_action(a) + S.tag(1, b'')
    a = Asm()
    trace_call(a, 'E2 ', 100)
    a.stop()
    t += I.do_action(a) + S.tag(1, b'')
    return S.swf(8, 100, 100, 30, 2, t)


if __name__ == '__main__':
    out = Path(sys.argv[1]) if len(sys.argv) > 1 else proj / 'tests' / 'm99-stack'
    out.mkdir(parents=True, exist_ok=True)
    (out / 'stack_m99.swf').write_bytes(build_default())
    (out / 'stack_deep_m99.swf').write_bytes(build_deep())
    print('wrote', out)
