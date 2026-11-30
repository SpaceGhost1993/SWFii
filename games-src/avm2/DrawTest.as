// WiiFlash BitmapData.draw test (AVM2) - Mission #6, public domain / CC0.
// Each check traces "DRW name expected=... got=... OK|FAIL" from getPixel32
// after BitmapData.draw (which needs the renderer's offscreen path), and the
// results are also shown on screen next to the drawn bitmaps.
package {
    import flash.display.Bitmap;
    import flash.display.BitmapData;
    import flash.display.Shape;
    import flash.display.Sprite;
    import flash.geom.ColorTransform;
    import flash.geom.Matrix;
    import flash.geom.Point;
    import flash.geom.Rectangle;
    import flash.text.TextField;
    import flash.text.TextFormat;

    public class DrawTest extends Sprite {
        private var log:TextField;
        private var fails:int = 0;

        public function DrawTest() {
            graphics.beginFill(0x202830);
            graphics.drawRect(0, 0, 640, 480);
            graphics.endFill();
            log = new TextField();
            log.defaultTextFormat = new TextFormat("_sans", 13, 0xE0F0E0);
            log.x = 330; log.y = 10; log.width = 300; log.height = 460;
            log.multiline = true; log.wordWrap = true;
            addChild(log);

            // 1. vector shape into a transparent bitmap
            var s:Shape = new Shape();
            s.graphics.beginFill(0xFF0000);
            s.graphics.drawRect(10, 10, 60, 40);
            s.graphics.endFill();
            s.graphics.beginFill(0x00FF00, 0.5);
            s.graphics.drawCircle(120, 50, 30);
            s.graphics.endFill();
            var a:BitmapData = new BitmapData(200, 100, true, 0x00000000);
            a.draw(s);
            show(a, 10, 10);
            check("shape red", a.getPixel32(40, 30), 0xFFFF0000);
            check("transparent corner", a.getPixel32(195, 95), 0x00000000);
            checkNear("half-alpha green", a.getPixel32(120, 50), 0x8000FF00, 3);

            // 2. matrix + colour transform onto an opaque bitmap with existing content
            var b:BitmapData = new BitmapData(200, 100, false, 0xFF0000FF);
            var m:Matrix = new Matrix();
            m.translate(100, 0);
            b.draw(s, m, new ColorTransform(0, 1, 1, 1, 0, 0, 0, 0));
            show(b, 10, 120);
            check("untouched blue", b.getPixel32(20, 80), 0xFF0000FF);
            check("translated+ct red->black", b.getPixel32(140, 30), 0xFF000000);

            // 3. text field into a bitmap (device font)
            var tf:TextField = new TextField();
            tf.defaultTextFormat = new TextFormat("_sans", 24, 0xFFFFFF);
            tf.text = "DRAW TEXT";
            tf.width = 200; tf.height = 40;
            var c:BitmapData = new BitmapData(200, 40, false, 0xFF000000);
            c.draw(tf);
            show(c, 10, 230);
            var white:int = 0;
            for (var y:int = 0; y < 40; y++) for (var x:int = 0; x < 200; x++) if ((c.getPixel(x, y) & 0xFF) > 128) white++;
            say("text pixels lit " + white + (white > 100 ? " OK" : " FAIL"));
            if (white <= 100) fails++;

            // 4. draw a bitmap into another one, then copyPixels (CPU op after a GPU-side draw)
            var d:BitmapData = new BitmapData(100, 50, true, 0);
            d.draw(a, new Matrix(0.5, 0, 0, 0.5));
            var e:BitmapData = new BitmapData(100, 50, true, 0);
            e.copyPixels(d, new Rectangle(0, 0, 100, 50), new Point(0, 0));
            show(e, 10, 290);
            check("scaled draw + copyPixels red", e.getPixel32(20, 15), 0xFFFF0000);

            // 5. clip rectangle
            var f:BitmapData = new BitmapData(100, 50, false, 0xFF000000);
            f.draw(s, null, null, null, new Rectangle(0, 0, 30, 50));
            show(f, 120, 290);
            check("inside clip", f.getPixel32(20, 20), 0xFFFF0000);
            check("outside clip", f.getPixel32(50, 20), 0xFF000000);

            say(fails == 0 ? "ALL DRAW CHECKS PASSED" : fails + " DRAW CHECKS FAILED");
            trace("DRW DONE fails=" + fails);
        }

        private function show(bd:BitmapData, x:Number, y:Number):void {
            var bm:Bitmap = new Bitmap(bd);
            bm.x = x; bm.y = y;
            addChild(bm);
        }

        private function hex(v:uint):String {
            var s:String = v.toString(16).toUpperCase();
            while (s.length < 8) s = "0" + s;
            return s;
        }

        private function check(name:String, got:uint, want:uint):void {
            var ok:Boolean = got == want;
            if (!ok) fails++;
            say(name + " want " + hex(want) + " got " + hex(got) + (ok ? " OK" : " FAIL"));
        }

        private function checkNear(name:String, got:uint, want:uint, tol:int):void {
            var ok:Boolean = true;
            for (var k:int = 0; k < 32; k += 8) {
                if (Math.abs(int((got >>> k) & 0xFF) - int((want >>> k) & 0xFF)) > tol) ok = false;
            }
            if (!ok) fails++;
            say(name + " want ~" + hex(want) + " got " + hex(got) + (ok ? " OK" : " FAIL"));
        }

        private function say(s:String):void {
            trace("DRW " + s);
            log.appendText(s + "\n");
        }
    }
}
