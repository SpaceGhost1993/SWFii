package {
 import flash.display.Sprite;
 import flash.text.TextField;
 import flash.text.TextFieldType;
 import flash.text.TextFormat;
 import flash.events.Event;
 import flash.events.KeyboardEvent;
 import flash.events.MouseEvent;
 public class ControlsTest extends Sprite {
  private var box:Sprite=new Sprite();
  private var held:Object={};
  private var status:TextField=new TextField();
  public function ControlsTest() {
   var title:TextField=new TextField();title.width=630;title.height=65;
   title.text="Original AVM2 controls test: arrows/WASD move green box.\nSpace/Z/X/C: key status. Click/drag box. HOME > RIGHT: settings.";addChild(title);
   box.graphics.beginFill(0x30a060);box.graphics.drawRect(0,0,50,50);box.graphics.endFill();box.x=300;box.y=250;addChild(box);
   status.y=380;status.width=630;status.height=60;addChild(status);
   var input:TextField=new TextField();input.x=30;input.y=80;input.width=560;input.height=65;
   input.type=TextFieldType.INPUT;input.border=true;input.background=true;input.backgroundColor=0xffffff;
   input.defaultTextFormat=new TextFormat("_sans",20,0);addChild(input);
   stage.addEventListener(KeyboardEvent.KEY_DOWN,function(e:KeyboardEvent):void{held[e.keyCode]=true;trace("KD:"+e.keyCode);status.text="Key down: "+e.keyCode+" Shift="+e.shiftKey+" Ctrl="+e.ctrlKey;});
   stage.addEventListener(KeyboardEvent.KEY_UP,function(e:KeyboardEvent):void{delete held[e.keyCode];trace("KU:"+e.keyCode);status.text="Key up: "+e.keyCode;});
   stage.addEventListener(MouseEvent.MOUSE_DOWN,function(e:MouseEvent):void{trace("MOUSE:down");});
   stage.addEventListener(MouseEvent.MOUSE_UP,function(e:MouseEvent):void{box.stopDrag();trace("MOUSE:up");});
   box.addEventListener(MouseEvent.MOUSE_DOWN,function(e:MouseEvent):void{box.startDrag();trace("DRAG:start");});
   addEventListener(Event.ENTER_FRAME,function(e:Event):void{
    box.x+=3*((held[39]||held[68]?1:0)-(held[37]||held[65]?1:0));
    box.y+=3*((held[40]||held[83]?1:0)-(held[38]||held[87]?1:0));
    trace("POS:"+box.x+","+box.y);
   });
   stage.focus=stage;trace("CONTROLS AVM2 READY");
  }
 }
}
