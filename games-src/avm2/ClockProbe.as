package {
 import flash.display.Sprite;
 import flash.events.Event;
 import flash.utils.getTimer;
 public class ClockProbe extends Sprite {
  private var count:int=0;
  public function ClockProbe(){trace("INIT:"+getTimer());addEventListener(Event.ENTER_FRAME,next);}
  private function next(e:Event):void {trace("CLOCK:"+getTimer());if(++count==4)removeEventListener(Event.ENTER_FRAME,next);}
 }
}
