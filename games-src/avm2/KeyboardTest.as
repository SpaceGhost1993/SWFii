package {
 import flash.display.Sprite;
 import flash.text.TextField;
 import flash.text.TextFieldType;
 import flash.text.TextFormat;
 import flash.events.Event;
 import flash.events.KeyboardEvent;
 import flash.events.TextEvent;
 public class KeyboardTest extends Sprite {
  private var t:TextField;
  public function KeyboardTest() {
   t=new TextField();t.x=30;t.y=70;t.width=560;t.height=80;t.type=TextFieldType.INPUT;
   t.defaultTextFormat=new TextFormat("_sans",24,0x000000);t.border=true;t.background=true;t.backgroundColor=0xffffff;
   addChild(t);stage.focus=t;
   stage.addEventListener(KeyboardEvent.KEY_DOWN,down);
   stage.addEventListener(KeyboardEvent.KEY_UP,up);
   t.addEventListener(Event.CHANGE,changed);
   t.addEventListener(TextEvent.TEXT_INPUT,entered);
   var title:TextField=new TextField();title.width=620;title.height=55;title.text="AVM2 keyboard: click field; HOME then UP opens native keys";addChild(title);
   trace("KEYBOARD AS3 READY");
  }
  private function down(e:KeyboardEvent):void {trace("KD:"+e.keyCode+":"+e.charCode+":"+e.shiftKey);}
  private function up(e:KeyboardEvent):void {trace("KU:"+e.keyCode+":"+e.charCode+":"+e.shiftKey);}
  private function changed(e:Event):void {trace("TEXT:"+t.text);}
  private function entered(e:TextEvent):void {trace("INPUT:"+e.text);}
 }
}
