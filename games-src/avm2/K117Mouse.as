// SWFii Mission 117 (K4) test fixture. CC0 1.0: no rights reserved.
// Counts left / right mouse presses and key presses, shows them in big text and traces each change.
package {
    import flash.display.Sprite;
    import flash.events.Event;
    import flash.events.MouseEvent;
    import flash.events.KeyboardEvent;
    import flash.text.TextField;
    import flash.text.TextFormat;

    public class K117Mouse extends Sprite {
        private var left:int = 0;
        private var right:int = 0;
        private var keys:int = 0;
        private var tf:TextField = new TextField();

        public function K117Mouse() {
            graphics.beginFill(0x203040);
            graphics.drawRect(0, 0, 640, 480);
            graphics.endFill();
            tf.defaultTextFormat = new TextFormat("_sans", 40, 0xFFFFFF);
            tf.width = 600; tf.height = 300; tf.x = 20; tf.y = 60;
            tf.mouseEnabled = false;
            addChild(tf);
            stage.addEventListener(MouseEvent.MOUSE_DOWN, onLeft);
            stage.addEventListener("rightMouseDown", onRight);
            stage.addEventListener(KeyboardEvent.KEY_DOWN, onKey);
            show();
        }
        private function onLeft(e:Event):void { left++; show(); }
        private function onRight(e:Event):void { right++; show(); }
        private function onKey(e:Event):void { keys++; show(); }
        private function show():void {
            tf.text = "LEFT " + left + "\nRIGHT " + right + "\nKEYS " + keys;
            trace("K117 LEFT " + left + " RIGHT " + right + " KEYS " + keys);
        }
    }
}
