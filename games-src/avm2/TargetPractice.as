// WiiFlash Target Practice — an original AS3 game used to validate the WiiFlash
// player (Ruffle on the Wii). Public domain / CC0 by the WiiFlash project.
//
// Exercises: device-font dynamic text (sizes, colours, alignment, updates),
// interactive buttons with hover (MOUSE_OVER/OUT) and CLICK, MOUSE_DOWN hit
// tests on moving targets (+ hitTestPoint), double-click (doubleClickEnabled),
// dragging (startDrag/stopDrag), keyboard (Enter/Space start the game),
// MOUSE_LEAVE, ENTER_FRAME animation, state transitions, restart, and
// SharedObject persistence of the best score.
//
// trace() lines prefixed "TP " document every state change for the test logs.
package {
    import flash.display.Shape;
    import flash.display.Sprite;
    import flash.events.Event;
    import flash.events.KeyboardEvent;
    import flash.events.MouseEvent;
    import flash.geom.Rectangle;
    import flash.net.SharedObject;
    import flash.text.TextField;
    import flash.text.TextFieldAutoSize;
    import flash.text.TextFormat;
    import flash.text.TextFormatAlign;
    import flash.utils.getTimer;

    public class TargetPractice extends Sprite {
        private static const W:int = 640;
        private static const H:int = 480;
        private static const ROUND_MS:int = 30000;
        private static const TOP:int = 56;

        private var state:String = "";
        private var title:Sprite = new Sprite();
        private var play:Sprite = new Sprite();
        private var over:Sprite = new Sprite();
        private var effects:Sprite = new Sprite();
        private var crosshair:Shape = new Shape();
        private var bg:Shape = new Shape();
        private var theme:int = 0;

        private var scoreText:TextField;
        private var timeText:TextField;
        private var bestTitle:TextField;
        private var resultText:TextField;
        private var speedText:TextField;
        private var knob:Sprite;
        private var targets:Array = [];
        private var seed:uint = 20261103;
        private var startMs:int;
        private var score:int;
        private var hits:int;
        private var shots:int;
        private var best:int;
        private var speed:Number = 1.0;
        private var so:SharedObject;

        public function TargetPractice() {
            trace("TP START");
            addChild(bg);
            drawBackground();
            addChild(title);
            addChild(play);
            addChild(over);
            addChild(effects);
            crosshair.graphics.lineStyle(2, 0xFFFFFF);
            crosshair.graphics.drawCircle(0, 0, 10);
            crosshair.graphics.moveTo(-16, 0); crosshair.graphics.lineTo(16, 0);
            crosshair.graphics.moveTo(0, -16); crosshair.graphics.lineTo(0, 16);
            crosshair.visible = false;
            addChild(crosshair);

            try {
                so = SharedObject.getLocal("wiiflash_target_practice");
                best = int(so.data.best);
                trace("TP SAVE loaded best=" + best);
            } catch (e:Error) {
                trace("TP SAVE unavailable: " + e.message);
            }
            buildTitle();
            buildPlay();
            buildOver();
            stage.addEventListener(MouseEvent.MOUSE_MOVE, onMove);
            stage.addEventListener(MouseEvent.MOUSE_DOWN, onStageDown);
            stage.addEventListener(Event.MOUSE_LEAVE, onLeave);
            stage.addEventListener(KeyboardEvent.KEY_DOWN, onKey);
            addEventListener(Event.ENTER_FRAME, onFrame);
            setState("title");
        }

        // ---------------------------------------------------------------- helpers
        private function text(size:int, colour:uint, align:String, w:int, bold:Boolean = false):TextField {
            var t:TextField = new TextField();
            t.defaultTextFormat = new TextFormat("_sans", size, colour, bold, false, false, null, null, align);
            t.selectable = false;
            t.mouseEnabled = false;
            t.width = w;
            t.height = size * 1.6 + 4;
            return t;
        }

        private function button(label:String, x:int, y:int, w:int, h:int, onClick:Function):Sprite {
            var b:Sprite = new Sprite();
            var face:Shape = new Shape();
            b.addChild(face);
            var t:TextField = text(24, 0xFFFFFF, TextFormatAlign.CENTER, w, true);
            t.text = label;
            t.y = (h - t.height) / 2 + 2;
            b.addChild(t);
            b.x = x; b.y = y;
            b.buttonMode = true;
            b.mouseChildren = false;
            var paint:Function = function(hover:Boolean):void {
                face.graphics.clear();
                face.graphics.lineStyle(3, hover ? 0xFFFF80 : 0xFFFFFF);
                face.graphics.beginFill(hover ? 0x40A040 : 0x2A6E2A);
                face.graphics.drawRoundRect(0, 0, w, h, 18, 18);
                face.graphics.endFill();
            };
            paint(false);
            b.addEventListener(MouseEvent.MOUSE_OVER, function(e:MouseEvent):void { paint(true); trace("TP HOVER " + label); });
            b.addEventListener(MouseEvent.MOUSE_OUT, function(e:MouseEvent):void { paint(false); });
            b.addEventListener(MouseEvent.CLICK, function(e:MouseEvent):void { trace("TP CLICK " + label); onClick(); });
            return b;
        }

        private function rnd():Number {
            seed = (seed * 1664525 + 1013904223) & 0xFFFFFFFF;
            return (seed >>> 8) / 16777216.0;
        }

        private function drawBackground():void {
            var c:Array = [0x14324A, 0x3A1E4A];
            bg.graphics.clear();
            bg.graphics.beginFill(c[theme]);
            bg.graphics.drawRect(0, 0, W, H);
            bg.graphics.endFill();
        }

        // ---------------------------------------------------------------- screens
        private function buildTitle():void {
            var t:TextField = text(40, 0xFFD040, TextFormatAlign.CENTER, W, true);
            t.text = "WiiFlash Target Practice";
            t.y = 40;
            title.addChild(t);
            var how:TextField = text(18, 0xE0E8F0, TextFormatAlign.CENTER, W - 80);
            how.multiline = true;
            how.wordWrap = true;
            how.height = 80;
            how.x = 40; how.y = 110;
            how.text = "Aim with the pointer and press A to hit the moving targets.\n" +
                       "Bullseye 100, inner ring 50, outer ring 25. You have 30 seconds.";
            title.addChild(how);
            bestTitle = text(20, 0x90FF90, TextFormatAlign.CENTER, W);
            bestTitle.y = 190;
            title.addChild(bestTitle);
            title.addChild(button("START", 220, 230, 200, 56, startGame));

            // drag test: target speed slider
            var track:Shape = new Shape();
            track.graphics.lineStyle(4, 0xA0A0A0);
            track.graphics.moveTo(200, 340); track.graphics.lineTo(440, 340);
            title.addChild(track);
            speedText = text(16, 0xFFFFFF, TextFormatAlign.CENTER, W);
            speedText.y = 306;
            title.addChild(speedText);
            knob = new Sprite();
            knob.graphics.beginFill(0xFFB030);
            knob.graphics.drawCircle(0, 0, 14);
            knob.graphics.endFill();
            knob.buttonMode = true;
            knob.y = 340;
            knob.x = 200 + (speed - 0.5) * 160;
            knob.addEventListener(MouseEvent.MOUSE_DOWN, function(e:MouseEvent):void {
                knob.startDrag(false, new Rectangle(200, 340, 240, 0));
                trace("TP DRAG start");
            });
            stage.addEventListener(MouseEvent.MOUSE_UP, function(e:MouseEvent):void {
                if (knob.parent) { knob.stopDrag(); }
            });
            title.addChild(knob);
            updateSpeed();

            // double-click test: swaps the background colour theme
            var dbl:Sprite = new Sprite();
            dbl.graphics.lineStyle(2, 0x80C0FF);
            dbl.graphics.beginFill(0x203850);
            dbl.graphics.drawRect(0, 0, 240, 44);
            dbl.graphics.endFill();
            var dt:TextField = text(16, 0x80C0FF, TextFormatAlign.CENTER, 240);
            dt.text = "Double-click: colour theme";
            dt.y = 11;
            dbl.addChild(dt);
            dbl.x = 200; dbl.y = 380;
            dbl.doubleClickEnabled = true;
            dbl.mouseChildren = false;
            dbl.addEventListener(MouseEvent.DOUBLE_CLICK, function(e:MouseEvent):void {
                theme = 1 - theme;
                drawBackground();
                trace("TP DOUBLECLICK theme=" + theme);
            });
            title.addChild(dbl);
            var keys:TextField = text(14, 0xA0B0C0, TextFormatAlign.CENTER, W);
            keys.text = "Keyboard: Enter or Space also starts (Wii: PLUS / 2)";
            keys.y = 440;
            title.addChild(keys);
        }

        private function updateSpeed():void {
            speed = 0.5 + (knob.x - 200) / 160;
            speedText.text = "Target speed: " + speed.toFixed(2) + "x  (drag the knob)";
        }

        private function buildPlay():void {
            var bar:Shape = new Shape();
            bar.graphics.beginFill(0x000000, 0.45);
            bar.graphics.drawRect(0, 0, W, TOP - 6);
            bar.graphics.endFill();
            play.addChild(bar);
            scoreText = text(26, 0xFFFFFF, TextFormatAlign.LEFT, 300, true);
            scoreText.x = 16; scoreText.y = 6;
            play.addChild(scoreText);
            timeText = text(26, 0xFFE060, TextFormatAlign.RIGHT, 300, true);
            timeText.x = W - 316; timeText.y = 6;
            play.addChild(timeText);
        }

        private function buildOver():void {
            var panel:Shape = new Shape();
            panel.graphics.lineStyle(3, 0xFFFFFF);
            panel.graphics.beginFill(0x000000, 0.7);
            panel.graphics.drawRoundRect(120, 90, 400, 300, 24, 24);
            panel.graphics.endFill();
            over.addChild(panel);
            var t:TextField = text(36, 0xFF6060, TextFormatAlign.CENTER, W, true);
            t.text = "TIME UP";
            t.y = 110;
            over.addChild(t);
            resultText = text(20, 0xFFFFFF, TextFormatAlign.CENTER, 400);
            resultText.multiline = true;
            resultText.x = 120; resultText.y = 170;
            resultText.height = 110;
            over.addChild(resultText);
            over.addChild(button("RESTART", 150, 300, 160, 56, startGame));
            over.addChild(button("TITLE", 330, 300, 160, 56, function():void { setState("title"); }));
        }

        private function setState(s:String):void {
            state = s;
            title.visible = (s == "title");
            play.visible = (s == "play" || s == "over");
            over.visible = (s == "over");
            if (s == "title") {
                bestTitle.text = "Best score: " + best;
                clearTargets();
            }
            trace("TP STATE " + s);
        }

        // ---------------------------------------------------------------- game
        private function startGame():void {
            score = 0; hits = 0; shots = 0;
            startMs = getTimer();
            clearTargets();
            for (var i:int = 0; i < 3; i++) { spawn(); }
            updateHud(ROUND_MS);
            setState("play");
        }

        private function clearTargets():void {
            for each (var t:Sprite in targets) { play.removeChild(t); }
            targets = [];
        }

        private function spawn():void {
            var t:Sprite = new Sprite();
            var rings:Array = [[34, 0xFFFFFF], [26, 0xC81E1E], [16, 0xFFFFFF], [8, 0xFA2828]];
            for each (var r:Array in rings) {
                t.graphics.beginFill(r[1]);
                t.graphics.drawCircle(0, 0, r[0]);
                t.graphics.endFill();
            }
            t.x = 60 + rnd() * (W - 120);
            t.y = TOP + 40 + rnd() * (H - TOP - 80);
            var a:Number = rnd() * Math.PI * 2;
            t.name = String(Math.cos(a) * 3) + "," + String(Math.sin(a) * 3);
            t.buttonMode = true;
            t.addEventListener(MouseEvent.MOUSE_DOWN, onTargetDown);
            play.addChild(t);
            targets.push(t);
        }

        private function onTargetDown(e:MouseEvent):void {
            if (state != "play") { return; }
            var t:Sprite = Sprite(e.currentTarget);
            // explicit hit test against the target's actual shape
            if (!t.hitTestPoint(e.stageX, e.stageY, true)) { return; }
            var d:Number = Math.sqrt(e.localX * e.localX + e.localY * e.localY);
            var pts:int = d <= 8 ? 100 : (d <= 16 ? 50 : 25);
            score += pts; hits++; shots++; // the stage listener does not see this shot (stopPropagation below)
            trace("TP HIT +" + pts + " score=" + score);
            pop(t.x, t.y, pts);
            play.removeChild(t);
            targets.splice(targets.indexOf(t), 1);
            spawn();
            if (targets.length < 5 && hits % 4 == 0) { spawn(); }
            e.stopPropagation();
        }

        private function onStageDown(e:MouseEvent):void {
            if (state == "play") { shots++; }
        }

        private function pop(x:Number, y:Number, pts:int):void {
            var f:TextField = text(22, pts == 100 ? 0xFFFF40 : 0xFFFFFF, TextFormatAlign.CENTER, 120, true);
            f.text = "+" + pts;
            f.x = x - 60; f.y = y - 20;
            effects.addChild(f);
            f.addEventListener(Event.ENTER_FRAME, function(ev:Event):void {
                f.y -= 2;
                f.alpha -= 0.05;
                if (f.alpha <= 0) {
                    f.removeEventListener(Event.ENTER_FRAME, arguments.callee);
                    effects.removeChild(f);
                }
            });
        }

        private function updateHud(left:int):void {
            scoreText.text = "Score: " + score;
            timeText.text = "Time: " + (Math.max(0, left) / 1000).toFixed(1);
        }

        private function endGame():void {
            var acc:int = shots > 0 ? Math.round(100 * hits / shots) : 0;
            var newBest:Boolean = score > best;
            if (newBest) {
                best = score;
                if (so) {
                    so.data.best = best;
                    var r:Object = null;
                    try { r = so.flush(); } catch (e:Error) { r = "error " + e.message; }
                    trace("TP SAVE flush " + r);
                }
            }
            resultText.text = "Score: " + score + "\nHits: " + hits + "   Accuracy: " + acc + "%\n" +
                              (newBest ? "NEW BEST SCORE!" : "Best: " + best);
            trace("TP GAMEOVER score=" + score + " hits=" + hits + " shots=" + shots + " best=" + best);
            setState("over");
        }

        // ---------------------------------------------------------------- events
        private function onFrame(e:Event):void {
            if (state == "title" && knob) { updateSpeed(); }
            if (state != "play") { return; }
            var left:int = ROUND_MS - (getTimer() - startMs);
            for each (var t:Sprite in targets) {
                var v:Array = t.name.split(",");
                var vx:Number = Number(v[0]), vy:Number = Number(v[1]);
                t.x += vx * speed; t.y += vy * speed;
                if (t.x < 34 || t.x > W - 34) { vx = -vx; t.x = Math.max(34, Math.min(W - 34, t.x)); }
                if (t.y < TOP + 34 || t.y > H - 34) { vy = -vy; t.y = Math.max(TOP + 34, Math.min(H - 34, t.y)); }
                t.name = String(vx) + "," + String(vy);
            }
            updateHud(left);
            if (left <= 0) { endGame(); }
        }

        private function onMove(e:MouseEvent):void {
            crosshair.visible = true;
            crosshair.x = e.stageX;
            crosshair.y = e.stageY;
        }

        private function onLeave(e:Event):void {
            crosshair.visible = false;
            trace("TP MOUSE_LEAVE");
        }

        private function onKey(e:KeyboardEvent):void {
            trace("TP KEY " + e.keyCode);
            if ((e.keyCode == 13 || e.keyCode == 32) && state != "play") { startGame(); }
        }
    }
}
