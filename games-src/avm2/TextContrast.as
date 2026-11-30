// Original Mission 9 hardware comparison diagnostic (CC0).
package {
    import flash.display.Sprite;
    import flash.text.TextField;
    import flash.text.TextFormat;
    public class TextContrast extends Sprite {
        public function TextContrast() {
            graphics.beginFill(0x404040); graphics.drawRect(0,0,640,480); graphics.endFill();
            graphics.beginFill(0x181818); graphics.drawRect(320,0,320,480); graphics.endFill();
            for (var i:int=0;i<8;i++) {
                var t:TextField=new TextField();
                t.defaultTextFormat=new TextFormat("_sans",12+i*3,i==6?0x999999:0xffffff);
                t.text="Aa Bb Cc Dd Ee Ff 0123456789";
                t.x=12; t.y=12+i*48; t.width=615; t.height=47;
                addChild(t);
            }
            trace("TEXT CONTRAST READY: white text on two grays; row 7 intentionally gray");
        }
    }
}
