// Original CC0 Mission 20 fixture: getChildByName through reparenting, renaming, duplicates and depth
// changes on lists large enough for a name filter. Behaviour is compared with the frozen M19 build.
package {
    import flash.display.DisplayObject;
    import flash.display.MovieClip;
    import flash.display.Sprite;

    public class ChildrenM20 extends MovieClip {
        private function id(d:DisplayObject):String {
            return d == null ? "null" : (d.parent == null ? "orphan:" : "") + d.name + "#" + d["tag"];
        }

        private function make(parent:Sprite, prefix:String, count:int):void {
            for (var i:int = 0; i < count; i++) {
                var m:MovieClip = new MovieClip();
                m.name = prefix + i;
                m.tag = prefix + i;
                parent.addChild(m);
            }
        }

        private function look(label:String, parent:Sprite, name:String):void {
            trace(label + " " + name + ": " + id(parent.getChildByName(name)));
            trace(label + " again " + name + ": " + id(parent.getChildByName(name)));
        }

        public function ChildrenM20() {
            var a:Sprite = new Sprite();
            var b:Sprite = new Sprite();
            var small:Sprite = new Sprite();
            addChild(a);
            addChild(b);
            addChild(small);
            make(a, "a", 40);
            make(b, "b", 40);
            make(small, "s", 3);
            look("start", a, "a0");
            look("start", a, "a39");
            look("start", a, "none");
            look("start", a, "A0");

            // Reparent with no rename: the receiving list has never seen this name.
            look("pre move", b, "a5");
            var mover:DisplayObject = a.getChildByName("a5");
            b.addChild(mover);
            look("moved into b", b, "a5");
            look("moved out of a", a, "a5");
            // Back again, at a chosen position.
            look("pre back", a, "a5");
            a.addChildAt(mover, 0);
            look("back in a", a, "a5");
            look("gone from b", b, "a5");
            // Across list sizes, both directions.
            look("pre small", small, "a6");
            var toSmall:DisplayObject = a.getChildByName("a6");
            small.addChild(toSmall);
            look("into small", small, "a6");
            look("left big", a, "a6");
            look("pre big", b, "s1");
            var toBig:DisplayObject = small.getChildByName("s1");
            b.addChild(toBig);
            look("into big", b, "s1");
            look("left small", small, "s1");

            // A child not yet on any list keeps its name when added; a removed one can be looked for.
            var loose:MovieClip = new MovieClip();
            loose.name = "loose";
            loose.tag = "loose";
            look("pre add", a, "loose");
            a.addChild(loose);
            look("added", a, "loose");
            a.removeChild(loose);
            look("removed", a, "loose");
            loose.name = "loose2";
            look("renamed while off the list", a, "loose2");
            a.addChild(loose);
            look("added renamed", a, "loose2");
            look("added old name", a, "loose");

            // Rename in place.
            look("pre rename", a, "fresh");
            a.getChildByName("a7").name = "fresh";
            look("renamed", a, "fresh");
            look("renamed old", a, "a7");

            // Duplicates: the winner follows display order.
            a.getChildByName("a10").name = "dup";
            a.getChildByName("a20").name = "dup";
            look("two", a, "dup");
            a.swapChildren(a.getChildAt(8), a.getChildAt(30));
            look("after unrelated swap", a, "dup");
            var first:DisplayObject = a.getChildByName("dup");
            a.setChildIndex(first, a.numChildren - 1);
            look("first moved to top", a, "dup");
            var second:DisplayObject = a.getChildByName("dup");
            a.removeChild(second);
            look("second removed", a, "dup");
            a.addChildAt(second, 0);
            look("second at bottom", a, "dup");
            b.addChild(second);
            look("second moved away", a, "dup");
            look("second arrived", b, "dup");

            // Case always matters in AVM2.
            look("case", b, "DUP");
            // Empty the list below any threshold and regrow it.
            while (b.numChildren > 2) {
                b.removeChildAt(0);
            }
            look("shrunk", b, "b39");
            look("shrunk miss", b, "b0");
            make(b, "z", 40);
            look("regrown", b, "z39");
            look("regrown miss", b, "b0");
            trace("END");
        }
    }
}
