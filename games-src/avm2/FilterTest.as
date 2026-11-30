// WiiFlash filter / cacheAsBitmap test (AVM2) - Mission #6, public domain / CC0.
// Fixed layout so tools/check-filters.py can probe pixels of the snapshot:
//  row 1 (y 40..100): BLUR red | GLOW white+green | DROPSHADOW blue | GRAYSCALE red
//  row 2 (y 220..280): cacheAsBitmap red | BEVEL (unsupported) red | applyFilter blur blue
package {
    import flash.display.Bitmap;
    import flash.display.BitmapData;
    import flash.display.Shape;
    import flash.display.Sprite;
    import flash.filters.BevelFilter;
    import flash.filters.BlurFilter;
    import flash.filters.ColorMatrixFilter;
    import flash.filters.DropShadowFilter;
    import flash.filters.GlowFilter;
    import flash.geom.Point;
    import flash.geom.Rectangle;
    import flash.text.TextField;
    import flash.text.TextFormat;

    public class FilterTest extends Sprite {
        public function FilterTest() {
            graphics.beginFill(0x808080);
            graphics.drawRect(0, 0, 640, 480);
            graphics.endFill();
            label("BLUR", 40, 140); label("GLOW", 200, 140); label("SHADOW", 360, 140); label("GRAY", 520, 140);
            label("CACHE", 40, 320); label("BEVEL", 200, 320); label("applyFilter", 360, 320);

            box(0xFF0000, 40, 40).filters = [new BlurFilter(16, 16, 1)];
            box(0xFFFFFF, 200, 40).filters = [new GlowFilter(0x00FF00, 1, 16, 16, 2, 1)];
            box(0x0000FF, 360, 40).filters = [new DropShadowFilter(14, 45, 0x000000, 1, 4, 4, 1, 1)];
            box(0xFF0000, 520, 40).filters = [new ColorMatrixFilter([0.3, 0.59, 0.11, 0, 0,
                                                                      0.3, 0.59, 0.11, 0, 0,
                                                                      0.3, 0.59, 0.11, 0, 0,
                                                                      0, 0, 0, 1, 0])];
            var c:Sprite = box(0xFF0000, 40, 220);
            c.cacheAsBitmap = true;
            box(0xFF0000, 200, 220).filters = [new BevelFilter()];

            var bd:BitmapData = new BitmapData(100, 100, true, 0);
            bd.fillRect(new Rectangle(20, 20, 60, 60), 0xFF0000FF);
            bd.applyFilter(bd, bd.rect, new Point(0, 0), new BlurFilter(16, 16, 1));
            var bm:Bitmap = new Bitmap(bd);
            bm.x = 340; bm.y = 200;
            addChild(bm);
            trace("FLT READY");
        }

        private function box(colour:uint, x:Number, y:Number):Sprite {
            var s:Sprite = new Sprite();
            s.graphics.beginFill(colour);
            s.graphics.drawRect(0, 0, 60, 60);
            s.graphics.endFill();
            s.x = x; s.y = y;
            addChild(s);
            return s;
        }

        private function label(t:String, x:Number, y:Number):void {
            var f:TextField = new TextField();
            f.defaultTextFormat = new TextFormat("_sans", 14, 0xFFFFFF);
            f.text = t; f.x = x; f.y = y; f.width = 140;
            addChild(f);
        }
    }
}
