// SWFii Mission 117 (A5) multi-file test, ActionScript 3. Original, public domain / CC0.
// Lives in <games>/mf117_as3/main_as3.swf; data files in data/, the child in levels/child_as3.swf.
// Every test reports exactly once: "MF3 <NAME> PASS" or "MF3 <NAME> FAIL ..." (trace + on-screen log).
// After 150 frames (5 s at 30 fps): tests without a result -> "MF3 <NAME> PENDING"; then "MF3 RESULT pass=P fail=F of N" and
// "MF3 ALL PASS" / "MF3 SOME FAILED".
package {
    import flash.display.Loader;
    import flash.display.Sprite;
    import flash.events.Event;
    import flash.events.IOErrorEvent;
    import flash.events.SecurityErrorEvent;
    import flash.external.ExternalInterface;
    import flash.media.Sound;
    import flash.net.URLLoader;
    import flash.net.URLLoaderDataFormat;
    import flash.net.URLRequest;
    import flash.net.URLVariables;
    import flash.text.TextField;
    import flash.text.TextFormat;
    import flash.utils.ByteArray;

    public class MF117Main extends Sprite {
        private static const GREETING:String = "hello from vars";
        private static const NAMES:Array = ["LOADER", "LOADBYTES", "URLTEXT", "URLBINARY", "URLVARS", "IMGPNG", "IMGJPG",
            "SOUND", "QUERY", "FRAGMENT", "MISSING", "NONASCII", "SPACE", "BACKSLASH", "DOT", "CASE", "PARENT", "HTTP",
            "ABSFILE", "CHILDREL", "EXTINT", "URL"];
        private var log:TextField;
        private var done:Object = {};
        private var npass:int = 0;
        private var nfail:int = 0;
        private var keep:Array = [];
        private var childLoader:Loader;

        public function MF117Main() {
            graphics.beginFill(0x182030);
            graphics.drawRect(0, 0, 640, 480);
            graphics.endFill();
            var title:TextField = new TextField();
            title.defaultTextFormat = new TextFormat("_sans", 20, 0xFFD240);
            title.width = 640; title.height = 30; title.y = 4;
            title.text = "SWFii M117 multi-file test (AS3)";
            addChild(title);
            log = new TextField();
            log.defaultTextFormat = new TextFormat("_sans", 12, 0xE6F0E6);
            log.x = 8; log.y = 36; log.width = 470; log.height = 440; log.multiline = true; log.wordWrap = true;
            addChild(log);
            say("MF3 START url=" + loaderInfo.url);

            // Loader.load: AS3 child from levels/ (it loads data/vars.txt itself -> CHILDREL)
            childLoader = new Loader();
            childLoader.x = 500; childLoader.y = 40;
            childLoader.contentLoaderInfo.addEventListener(Event.COMPLETE, function(e:Event):void {
                result("LOADER", childLoader.content != null, "content=" + childLoader.content);
            });
            childLoader.contentLoaderInfo.addEventListener(IOErrorEvent.IO_ERROR, function(e:IOErrorEvent):void {
                result("LOADER", false, e.text);
            });
            addChild(childLoader);
            childLoader.load(new URLRequest("levels/child_as3.swf"));

            // URLLoader binary + Loader.loadBytes
            var bin:URLLoader = new URLLoader();
            bin.dataFormat = URLLoaderDataFormat.BINARY;
            keep.push(bin);
            bin.addEventListener(Event.COMPLETE, function(e:Event):void {
                var b:ByteArray = bin.data as ByteArray;
                result("URLBINARY", b != null && b.length > 8, "length=" + (b ? b.length : -1));
                var lb:Loader = new Loader();
                keep.push(lb);
                lb.contentLoaderInfo.addEventListener(Event.COMPLETE, function(e2:Event):void {
                    result("LOADBYTES", lb.content != null, "content=" + lb.content);
                });
                lb.contentLoaderInfo.addEventListener(IOErrorEvent.IO_ERROR, function(e2:IOErrorEvent):void {
                    result("LOADBYTES", false, e2.text);
                });
                lb.x = 560; lb.y = 40;
                addChild(lb);
                lb.loadBytes(b);
            });
            bin.addEventListener(IOErrorEvent.IO_ERROR, function(e:IOErrorEvent):void {
                result("URLBINARY", false, e.text); result("LOADBYTES", false, "no bytes");
            });
            bin.load(new URLRequest("levels/child_as3.swf"));

            // URLLoader variables
            var vl:URLLoader = new URLLoader();
            vl.dataFormat = URLLoaderDataFormat.VARIABLES;
            keep.push(vl);
            vl.addEventListener(Event.COMPLETE, function(e:Event):void {
                var v:URLVariables = vl.data as URLVariables;
                result("URLVARS", v != null && v.greeting == GREETING, "greeting=" + (v ? v.greeting : null));
            });
            vl.addEventListener(IOErrorEvent.IO_ERROR, function(e:IOErrorEvent):void { result("URLVARS", false, e.text); });
            vl.load(new URLRequest("data/vars.txt"));

            // images
            image("IMGPNG", "data/pic.png", 16, 500, 140);
            image("IMGJPG", "data/pic.jpg", 32, 560, 140);

            // Sound.load
            var snd:Sound = new Sound();
            keep.push(snd);
            snd.addEventListener(Event.COMPLETE, function(e:Event):void {
                result("SOUND", snd.length > 0, "length=" + snd.length);
            });
            snd.addEventListener(IOErrorEvent.IO_ERROR, function(e:IOErrorEvent):void { result("SOUND", false, e.text); });
            snd.load(new URLRequest("data/tone.mp3"));

            // text loads: URL variants
            text("URLTEXT", "data/vars.txt", true);
            text("QUERY", "data/vars.txt?v=3", true);
            text("FRAGMENT", "data/vars.txt#part", true);
            text("NONASCII", "data/数据.txt", true);
            text("SPACE", "data/with space.txt", true);
            text("BACKSLASH", "data\\vars.txt", true);
            text("DOT", "./data/vars.txt", true);
            text("CASE", "DATA/Vars.TXT", true);
            text("PARENT", "../mf117_shared/shared.txt", true);
            text("HTTP", "http://www.example.com/games/mf117_as3/data/vars.txt", true);
            text("MISSING", "data/missing.txt", false);
            var u:String = loaderInfo.url;
            text("ABSFILE", u.substr(0, u.lastIndexOf("/") + 1) + "data/vars.txt", true);

            // ExternalInterface: no browser -> available is false and nothing throws
            try {
                result("EXTINT", ExternalInterface.available == false, "available=" + ExternalInterface.available);
            } catch (err:Error) {
                result("EXTINT", false, "threw " + err);
            }
            result("URL", u.indexOf("main_as3.swf") >= 0, "url=" + u);

            var frames:int = 0;
            addEventListener(Event.ENTER_FRAME, function tick(e:Event):void {
                if (++frames < 150) return;
                removeEventListener(Event.ENTER_FRAME, tick);
                var c:Object = childLoader.content;
                if (!done["CHILDREL"]) {
                    if (c != null && c.hasOwnProperty("relResult") && c["relResult"] != null) {
                        result("CHILDREL", c["relResult"] == "PASS", String(c["relResult"]));
                    }
                }
                finish();
            });
        }

        private function image(name:String, url:String, w:int, x:int, y:int):void {
            var l:Loader = new Loader();
            l.x = x; l.y = y;
            keep.push(l);
            l.contentLoaderInfo.addEventListener(Event.COMPLETE, function(e:Event):void {
                result(name, l.content != null && int(l.content.width) == w, "width=" + (l.content ? l.content.width : -1));
            });
            l.contentLoaderInfo.addEventListener(IOErrorEvent.IO_ERROR, function(e:IOErrorEvent):void { result(name, false, e.text); });
            addChild(l);
            l.load(new URLRequest(url));
        }

        private function text(name:String, url:String, expectOk:Boolean):void {
            var t:URLLoader = new URLLoader();
            keep.push(t);
            t.addEventListener(Event.COMPLETE, function(e:Event):void {
                var s:String = String(t.data);
                if (expectOk) result(name, s.indexOf("greeting=hello") >= 0, "data=" + s.substr(0, 40));
                else result(name, false, "loaded although missing");
            });
            t.addEventListener(IOErrorEvent.IO_ERROR, function(e:IOErrorEvent):void {
                result(name, !expectOk, "io error " + e.text);
            });
            t.addEventListener(SecurityErrorEvent.SECURITY_ERROR, function(e:SecurityErrorEvent):void {
                result(name, false, "security error " + e.text);
            });
            try {
                t.load(new URLRequest(url));
            } catch (err:Error) {
                result(name, false, "threw " + err);
            }
        }

        private function result(name:String, ok:Boolean, detail:String):void {
            if (done[name]) return;
            done[name] = true;
            if (ok) { npass++; say("MF3 " + name + " PASS"); }
            else { nfail++; say("MF3 " + name + " FAIL " + detail); }
        }

        private function finish():void {
            for each (var n:String in NAMES) {
                if (!done[n]) { done[n] = true; nfail++; say("MF3 " + n + " PENDING (no result)"); }
            }
            say("MF3 RESULT pass=" + npass + " fail=" + nfail + " of " + NAMES.length);
            say(npass == NAMES.length ? "MF3 ALL PASS" : "MF3 SOME FAILED");
        }

        private function say(s:String):void {
            trace(s);
            log.appendText(s + "\n");
        }
    }
}
