// SWFii Mission 117 (A5) child movie for MF117Main (levels/child_as3.swf). Original, public domain / CC0.
// Draws a small box and loads "data/vars.txt" itself. Flash resolves an AS3 relative URL against the root movie
// (as Ruffle does), so the file found is <main folder>/data/vars.txt, not levels/data/vars.txt.
// relResult: null while loading, then "PASS" or "FAIL <why>" (read by MF117Main).
package {
    import flash.display.Sprite;
    import flash.events.Event;
    import flash.events.IOErrorEvent;
    import flash.net.URLLoader;
    import flash.net.URLRequest;

    public class MF117Child extends Sprite {
        public var relResult:String = null;
        private var l:URLLoader;

        public function MF117Child() {
            graphics.beginFill(0x3C78FF);
            graphics.drawRect(0, 0, 40, 30);
            graphics.endFill();
            l = new URLLoader();
            l.addEventListener(Event.COMPLETE, function(e:Event):void {
                relResult = String(l.data).indexOf("greeting=hello") >= 0 ? "PASS" : "FAIL data=" + String(l.data).substr(0, 30);
                trace("MF3 child loaded data/vars.txt: " + relResult);
            });
            l.addEventListener(IOErrorEvent.IO_ERROR, function(e:IOErrorEvent):void {
                relResult = "FAIL " + e.text;
                trace("MF3 child load failed: " + e.text);
            });
            l.load(new URLRequest("data/vars.txt"));
        }
    }
}
