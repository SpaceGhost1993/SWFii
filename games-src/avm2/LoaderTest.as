// WiiFlash Loader Test (AVM2 / ActionScript 3) - Mission #6, public domain / CC0.
// Uses the files written by games-src/avm1/gen_loader_avm1.py in loader_test/.
// Loader.load (AVM1 child -> AVM1Movie), URLLoader text + URLVariables,
// URLLoader binary + Loader.loadBytes, Loader.unload, and three loads that must
// fail with IOErrorEvent/SecurityErrorEvent: sandbox escape, network, missing.
// Every result: trace "LDB ..." and a line in the on-screen log.
package {
    import flash.display.Loader;
    import flash.display.Sprite;
    import flash.events.Event;
    import flash.events.IOErrorEvent;
    import flash.events.SecurityErrorEvent;
    import flash.net.URLLoader;
    import flash.net.URLLoaderDataFormat;
    import flash.net.URLRequest;
    import flash.net.URLVariables;
    import flash.text.TextField;
    import flash.text.TextFormat;
    import flash.utils.ByteArray;

    public class LoaderTest extends Sprite {
        private var log:TextField;
        private var frames:int = 0;
        private var loader:Loader;

        public function LoaderTest() {
            graphics.beginFill(0x182030);
            graphics.drawRect(0, 0, 640, 480);
            graphics.endFill();
            var title:TextField = new TextField();
            title.defaultTextFormat = new TextFormat("_sans", 26, 0xFFD040);
            title.width = 640; title.height = 40; title.y = 8; title.x = 140;
            title.text = "WiiFlash Loader Test (AVM2)";
            addChild(title);
            log = new TextField();
            log.defaultTextFormat = new TextFormat("_sans", 15, 0xE6F0E6);
            log.x = 16; log.y = 50; log.width = 460; log.height = 420;
            log.multiline = true; log.wordWrap = true;
            addChild(log);
            say("START");

            loader = new Loader();
            loader.x = 500; loader.y = 60;
            loader.contentLoaderInfo.addEventListener(Event.INIT, function (e:Event):void {
                say("LOADER init " + loader.contentLoaderInfo.contentType + " " + loader.width + "x" + loader.height);
            });
            loader.contentLoaderInfo.addEventListener(IOErrorEvent.IO_ERROR, function (e:IOErrorEvent):void {
                say("LOADER ioError " + e.text);
            });
            addChild(loader);
            loader.load(new URLRequest("loader_test/child_avm1.swf"));

            var vars:URLLoader = new URLLoader();
            vars.dataFormat = URLLoaderDataFormat.VARIABLES;
            vars.addEventListener(Event.COMPLETE, function (e:Event):void {
                var v:URLVariables = URLVariables(vars.data);
                say("VARS complete greeting=" + v.greeting + " n=" + v.n);
            });
            vars.load(new URLRequest("loader_test/vars.txt"));

            var text:URLLoader = new URLLoader();
            text.addEventListener(Event.COMPLETE, function (e:Event):void {
                var x:XML = new XML(text.data);
                say("XML complete root=" + x.name() + " item=" + x.item[0] + " id=" + x.item[0].@id);
            });
            text.load(new URLRequest("loader_test/data.xml"));

            var bin:URLLoader = new URLLoader();
            bin.dataFormat = URLLoaderDataFormat.BINARY;
            bin.addEventListener(Event.COMPLETE, function (e:Event):void {
                var b:ByteArray = ByteArray(bin.data);
                b.position = 0;
                say("BINARY complete " + b.length + " bytes, starts " + b.readUTFBytes(3));
                b.position = 0;
                var l2:Loader = new Loader();
                l2.x = 500; l2.y = 170;
                l2.contentLoaderInfo.addEventListener(Event.INIT, function (e:Event):void {
                    say("LOADBYTES init " + l2.width + "x" + l2.height);
                });
                addChild(l2);
                l2.loadBytes(b);
            });
            bin.load(new URLRequest("loader_test/child_avm1.swf"));

            failing("SANDBOX ../../saves", "../../saves/secret.txt");
            failing("NETWORK http", "http://example.com/x.txt");
            failing("MISSING", "loader_test/missing.txt");
            addEventListener(Event.ENTER_FRAME, onFrame);
        }

        private function failing(label:String, url:String):void {
            var u:URLLoader = new URLLoader();
            u.addEventListener(Event.COMPLETE, function (e:Event):void { say(label + " UNEXPECTED complete"); });
            u.addEventListener(IOErrorEvent.IO_ERROR, function (e:IOErrorEvent):void { say(label + " ioError"); });
            u.addEventListener(SecurityErrorEvent.SECURITY_ERROR, function (e:SecurityErrorEvent):void {
                say(label + " securityError");
            });
            try {
                u.load(new URLRequest(url));
            } catch (err:Error) {
                say(label + " threw " + err.name);
            }
        }

        private function onFrame(e:Event):void {
            frames++;
            if (frames == 40) {
                loader.unload();
                say("UNLOAD requested");
            }
            if (frames == 60) {
                say("AFTER UNLOAD loader content=" + loader.content + " numChildren=" + loader.numChildren);
                say("DONE");
                removeEventListener(Event.ENTER_FRAME, onFrame);
            }
        }

        private function say(s:String):void {
            trace("LDB " + s);
            log.appendText(s + "\n");
        }
    }
}
