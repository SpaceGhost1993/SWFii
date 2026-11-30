// WiiFlash NO_SCALE stage test (AVM2) - Mission #6, public domain / CC0.
// Declared stage 920x320 (like Flixel portal builds). With StageScaleMode.NO_SCALE
// the game expects a 920x320 window; WiiFlash presents it zoomed to fit 640x480.
// Red marker in the top-left corner, green in the bottom-right corner of the
// declared stage area, blue frame around it; traces the stage size Flash reports.
package {
    import flash.display.Sprite;
    import flash.display.StageAlign;
    import flash.display.StageScaleMode;
    import flash.events.MouseEvent;

    public class NoScaleTest extends Sprite {
        public function NoScaleTest() {
            stage.scaleMode = StageScaleMode.NO_SCALE;
            stage.align = StageAlign.TOP_LEFT;
            graphics.lineStyle(4, 0x0000FF);
            graphics.beginFill(0x303030);
            graphics.drawRect(0, 0, 920, 320);
            graphics.endFill();
            graphics.lineStyle();
            graphics.beginFill(0xFF0000);
            graphics.drawRect(0, 0, 40, 40);
            graphics.endFill();
            graphics.beginFill(0x00FF00);
            graphics.drawRect(880, 280, 40, 40);
            graphics.endFill();
            trace("NSC stage " + stage.stageWidth + "x" + stage.stageHeight);
            stage.addEventListener(MouseEvent.MOUSE_DOWN, function (e:MouseEvent):void {
                trace("NSC click stage " + Math.round(e.stageX) + "," + Math.round(e.stageY));
            });
        }
    }
}
