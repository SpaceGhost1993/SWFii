package {
 import flash.display.Sprite;
 import flash.display.Bitmap;
 import flash.display.BitmapData;
 import flash.geom.Matrix;
 import flash.geom.Rectangle;
 import flash.geom.ColorTransform;
 import flash.text.TextField;
 public class OffscreenBounded extends Sprite {
  public function OffscreenBounded() {
   var title:TextField=new TextField();title.width=630;title.height=60;
   title.text="Original bounded offscreen test: full logical pixels, GX downscale preserved";addChild(title);
   var b:BitmapData=new BitmapData(2304,64,true,0x80402010);
   var s:Sprite=new Sprite();s.graphics.beginFill(0x00ff00,1);s.graphics.drawRect(0,0,2,32);s.graphics.endFill();
   try {
    b.draw(s,new Matrix(1,0,0,1,1153,8),null,null,new Rectangle(1153,8,1,32));
    trace("DRAW:ok");trace("PIXEL:"+b.getPixel32(1153,16).toString(16));
    trace("OUTSIDE:"+b.getPixel32(1154,16).toString(16));
    b.setPixel32(2001,42,0xff123456); // update_texture must refresh logical backing
    b.draw(s,new Matrix(1,0,0,1,100,0));
    trace("PRESERVE:"+b.getPixel32(2001,42).toString(16));
    trace("SECOND:"+b.getPixel32(100,0).toString(16));
   }catch(e:Error){trace("DRAW:failed:"+e.message);}
   var bitmap:Bitmap=new Bitmap(b);bitmap.y=90;bitmap.scaleX=0.25;bitmap.scaleY=2;addChild(bitmap);
   // Ordinary target: masks, transforms, alpha, filters are compared unchanged.
   var small:BitmapData=new BitmapData(128,64,true,0);
   small.draw(s,new Matrix(0,1,-1,0,60,10),new ColorTransform(1,1,1,0.5));
   trace("SMALL:"+small.getPixel32(45,10).toString(16));
   var smallView:Bitmap=new Bitmap(small);smallView.y=260;addChild(smallView);
  }
 }
}
