slint::slint! { #[edition = "1.19"]
import { Switch, ComboBox, Button, Slider, SpinBox, Palette, ScrollView } from "std-widgets.slint";

component Nav inherits Rectangle {
    in property <string> label;
    in property <string> glyph;
    in property <bool> current;
    callback activate();
    height: 40px;
    background: root.current ? ((Palette.background.red < 128) ? #ffffff12 : #0000000c) : hit.has-hover ? #88888814 : transparent;
    border-radius: 6px;
    border-width: focus.has-focus ? 1px : 0;
    border-color: Palette.foreground;
    accessible-role: button;
    accessible-label: label;
    accessible-action-default => { root.activate(); }
    if current: Rectangle {width: 3px; height: 18px; x: 0; y: 11px; border-radius: 2px; background: Palette.accent-background;}
    HorizontalLayout {
        padding-left: 15px; spacing: 12px;
        Text {accessible-role: none; text: root.glyph; font-family: "Segoe Fluent Icons"; font-size: 16px; width: 18px; color: Palette.foreground; vertical-alignment: center;}
        Text {text: root.label; font-size: 14px; color: Palette.foreground; vertical-alignment: center;}
    }
    focus := FocusScope {
        key-pressed(ev) => {
            if ev.text == Key.Return || ev.text == " " { root.activate(); return accept; }
            return reject;
        }
    }
    hit := TouchArea {clicked => { root.activate(); }}
}
component Note inherits Text {
    color: Palette.foreground;opacity: 0.72;font-size: 13px;
    wrap: word-wrap;vertical-alignment: center;
}
component Tile inherits Rectangle {
    in property <string> title;
    in property <string> description;
    in property <string> glyph;
    min-height: 76px;
    vertical-stretch: 0;
    background: (Palette.background.red < 128) ? #2b2b2b : #ffffff;
    border-color: (Palette.background.red < 128) ? #ffffff10 : #00000012;
    border-width: 1px; border-radius: 7px;
    HorizontalLayout {
        padding-left: 18px; padding-right: 18px; padding-top: 12px; padding-bottom: 12px;spacing: 14px;
        Text {accessible-role: none; text: root.glyph; font-family: "Segoe Fluent Icons"; font-size: 19px;color: Palette.foreground; vertical-alignment: center;width: 23px;}
        VerticalLayout {
            alignment: center;spacing: 4px; horizontal-stretch: 1;
            Text {text: root.title; color: Palette.foreground; font-size: 14px; font-weight: 500;wrap: word-wrap;}
            if root.description!="": Note {text: root.description;}
        }
        VerticalLayout {alignment: center; HorizontalLayout {alignment: end; spacing: 10px; @children}}
    }
}
component Heading inherits Text {
    height: 30px;font-size: 14px;font-weight: 600;color: Palette.foreground; vertical-alignment: center;
}
component Brand inherits Rectangle {
    in property <length> side: 32px;
    width: side; height: side;border-radius: side / 3; background: Palette.accent-background;
    Rectangle {x: 0.30 * root.side;y: 0.21 * root.side; width: 0.14 * root.side;height: 0.56 * root.side;border-radius: 1px;background: Palette.accent-foreground;}
    Rectangle {x: 0.30 * root.side;y: 0.64 * root.side; width: 0.42 * root.side;height: 0.13 * root.side;border-radius: 1px;background: Palette.accent-foreground;}
}
export struct DisplayRow {
    key: string,
    name: string,
    detail: string,
    mode: int,
}
export struct AppRow { name:string, path:string, app-id:string, icon:image }
export component App inherits Window {
    title: "Lutetium";
    default-font-family: "Segoe UI";
    default-font-size: 14px;
    min-width: 720px; preferred-width: 852px;
    min-height: 445px; preferred-height: 692px;
    background: (Palette.background.red < 128) ? #202020 : #f4f6f9;
    out property <bool> dark: Palette.background.red < 128;
    in-out property <int> page: 0;
    in-out property <bool> on;
    in-out property <bool> pause;
    in-out property <bool> manual;
    in-out property <int> resume;
    in property <bool> locked;
    in property <string> lock-key;
    in property <string> exclude-key;
    in property <string> warning;
    in-out property <int> recording: -1;
    in property <[AppRow]> excluded;
    in-out property <[AppRow]> running;
    in-out property <bool> picking;
    callback capture(int);
    callback choose(int);
    callback edit-app(AppRow,bool);
    in-out property <bool> startup;
    in-out property <bool> trace;
    in-out property <int> delay: 100;
    in-out property <int> theme;
    in property <bool> online;
    in property <bool> marker;
    in property <string> status;
    in property <string> problem;
    in property <string> diagnostics;
    in property <string> version;
    in property <[DisplayRow]> displays;
    callback display-mode(string, int);
    callback apply(int,int);
    callback action(int);
    changed theme => {
        Palette.color-scheme = root.theme==1 ? ColorScheme.light : root.theme==2 ? ColorScheme.dark : ColorScheme.unknown;
    }
    HorizontalLayout {
        VerticalLayout {
            width: 196px;padding: 12px;spacing: 4px;
            HorizontalLayout {height: 62px; padding-left: 12px;spacing: 11px;
                VerticalLayout {alignment: center; Brand {}}
                Text {text:"Lutetium"; color: Palette.foreground; font-size: 19px; font-weight: 600; vertical-alignment: center;}
            }
            Rectangle {height: 12px;}
            Nav {label: "Window Focus";glyph: "\u{e7f4}";current: root.page==0;activate => {root.page=0;}}
            Nav {label:"Hotkeys";glyph:"\u{e765}";current: root.page==1;activate => {root.page=1;}}
            Rectangle {vertical-stretch: 1;}
            Nav {label:"Settings";glyph:"\u{e713}";current: root.page==2;activate => {root.page=2;}}
            Nav {label:"About";glyph:"\u{e946}";current: root.page==3;activate => {root.page=3;}}
        }
        Rectangle {width: 1px;background: (Palette.background.red < 128) ? #ffffff0f : #00000010;}
        VerticalLayout {
            padding-left: 30px; padding-right: 30px; padding-top: 25px; padding-bottom: 18px; spacing: 10px;
            Text {text: root.page==0 ? "Window Focus" : root.page==1 ? "Hotkeys" : root.page==2 ? "Settings" : "About";font-size: 28px;font-weight: 600;color: Palette.foreground;height: 44px;}
            if !root.online || root.problem!="": HorizontalLayout {
                spacing: 10px;
                Text {text: root.problem=="" ? "Connecting to the background engine…" : root.problem; color: (Palette.background.red < 128) ? #ffbe88 : #9b4811; wrap: word-wrap;}
                if !root.online: Button {text: "Reconnect"; clicked=>{root.action(0);}}
            }
            ScrollView {
                vertical-stretch: 1;
                VerticalLayout {
                    spacing: 6px; padding-right: 5px;
                    if root.page==0: VerticalLayout {
                        spacing: 6px;
                        Note {text:"Activate a window by resting the pointer over it.";height: 28px;}
                        Rectangle {height:6px;}
                        Tile {
                            glyph: "\u{e7f4}"; title:"Enable Window Focus";description: root.online ? root.status : "Unavailable";
                            Switch {enabled: root.online; checked <=> root.on; accessible-label: "Enable Window Focus"; toggled => {root.apply(0,self.checked ? 1 : 0);}}
                        }
                        Rectangle {height: 10px;}
                        Heading {text:"Activation";}
                        Tile {glyph:"\u{e916}"; title:"Activation delay"; description: "Milliseconds";
                            Slider {minimum:0;maximum:1000;step:1;value:root.delay;preferred-width: max(86px,min(200px,root.width - 620px));enabled: root.online;accessible-label:"Delay in milliseconds"; changed(v)=>{root.delay=round(v);} released(v)=>{root.apply(1,round(v));}}
                            VerticalLayout {alignment: center;SpinBox {minimum:0;maximum:1000; value <=> root.delay;enabled:root.online; accessible-label: "Delay in milliseconds";edited(v)=>{root.apply(1,v);}}}
                        }
                        Tile {glyph:"\u{e765}";title:"Pause while holding Left Ctrl";description:"In Always mode, release to resume without moving.";
                            Switch {enabled:root.online;checked <=> root.pause;accessible-label:"Pause with Left Ctrl";toggled=>{root.apply(2,self.checked ? 1 : 0);}}
                        }
                        Rectangle {height: 6px;}
                        Heading {text:"Manual switching";}
                        Tile {glyph:"\u{e72e}";title:"Manual Focus Protection"; description:"After Alt+Tab, Task View or a taskbar switch, pause until you rest the pointer on the selected window or click another window.";
                            Switch {enabled:root.online; checked <=> root.manual;accessible-label:"Manual Focus Protection";toggled=>{root.apply(6,self.checked ? 1 : 0);}}
                        }
                        Tile {glyph:"\u{e916}";title:"Resume delay";description:"How long the pointer must stay on a visible part of the window. Leaving it resets the timer.";
                            ComboBox {width:118px;enabled:root.online && root.manual;model:["100 ms","150 ms","200 ms","250 ms","300 ms","350 ms","400 ms","450 ms","500 ms"];current-index:(root.resume - 100)/50;accessible-label:"Resume delay";selected(v)=>{root.apply(7,100 + 50*self.current-index);}}
                        }
                        Heading {text:"Monitors";}
                        Note {text:root.pause ? "Restore on entry returns to the last active window once after the delay. Hold Left Ctrl to skip the entry." : "Restore on entry returns to the last active window once after the delay.";}
                        if root.displays.length == 0: Note {text:"Waiting for display information…";}
                        for display in root.displays: Tile {
                            glyph:"\u{e7f4}"; title:display.name; description:display.detail; min-height: 62px;
                            ComboBox {
                                width: 184px; enabled:root.online;
                                accessible-label:display.name + " focus mode";
                                model:["Always","Restore on entry","Disabled"];
                                current-index:display.mode;
                                selected(v)=>{root.display-mode(display.key,self.current-index);}
                            }
                        }
                        Rectangle {height: 8px;}
                        Note {text:"Closing this window keeps Lutetium in the system tray.";}
                    }
                    if root.page==1: VerticalLayout {
                        spacing: 6px;
                        if root.warning!="": Note {text:root.warning;}
                        if root.recording>=0: Note {text:"Press Ctrl, Alt or Win with a letter, number or F1–F11. Esc cancels.";}
                        Tile {glyph:root.locked ? "\u{e72e}" : "\u{e785}"; title:"Temporary Focus Lock";
                            description:(root.locked ? "Locked" : "Unlocked") + " · Press again or click another window to unlock.";
                            Button {text:root.recording==0 ? "Cancel" : root.lock-key; enabled:root.online;clicked=>{root.capture(0);}}
                        }
                        Tile {glyph:"\u{e737}"; title:"Permanent App Exclusion";
                            description:"Add or remove the active app. Focus can enter an excluded app but won’t leave it automatically.";
                            Button {text:root.recording==1 ? "Cancel" : root.exclude-key; enabled:root.online;clicked=>{root.capture(1);}}
                        }
                        HorizontalLayout {alignment:end;
                            Button {text:"Restore defaults";enabled:root.online; clicked=>{root.capture(2);}}
                        }
                        Rectangle {height:6px;}
                        Heading {text:root.picking ? "Choose a running application" : "Excluded Applications";}
                        HorizontalLayout {spacing:8px;alignment:start;
                            Button {text:root.picking ? "Back to exclusions" : "Running apps";enabled:root.online;clicked=>{root.choose(0);}}
                            if !root.picking: Button {text:"Browse for EXE…";enabled:root.online;clicked=>{root.choose(1);}}
                        }
                        if !root.picking && root.excluded.length==0: Note {text:"No applications excluded.";height:40px;}
                        if root.picking && root.running.length==0: Note {text:"No other applications available.";height:40px;}
                        for item in (root.picking ? root.running : root.excluded): Rectangle {
                            height:68px;border-radius:7px;background:root.dark ? #2b2b2b : #ffffff;
                            HorizontalLayout {padding-left:16px;padding-right:14px;spacing:12px;
                                VerticalLayout {alignment:center;Image {source:item.icon;width:28px;height:28px;image-fit:contain;}}
                                VerticalLayout {alignment:center;spacing:3px;horizontal-stretch:1;
                                    Text {text:item.name;color:Palette.foreground;overflow:elide;}
                                    Text {text:item.path;color:Palette.foreground;opacity:0.68;font-size:12px;overflow:elide;}
                                }
                                VerticalLayout {alignment:center;Button {text:root.picking ? "Add" : "Remove";enabled:root.online;clicked=>{root.edit-app(item,root.picking);}}}
                            }
                        }
                    }
                    if root.page==2: VerticalLayout {
                        spacing: 6px;
                        Tile {title:"Start with Windows";glyph:"\u{e7e8}";description:"Run in the system tray when you sign in.";
                            Switch {enabled:root.online;checked <=> root.startup;accessible-label:"Start with Windows";toggled=>{root.apply(3,self.checked ? 1 : 0);}}
                        }
                        Tile {title:"Theme";glyph:"\u{e790}";
                            ComboBox {width: 160px; model:["System","Light","Dark"];current-index <=> root.theme; enabled:root.online;accessible-label:"Theme";selected(v)=>{root.apply(4,self.current-index);}}
                        }
                        Heading {text:"Local diagnostics";}
                        Tile {title:"Full Trace";glyph:"\u{e9d9}";description:root.marker ? "Press Win + Alt + F10 to mark a problem." : "The optional marker shortcut is unavailable.";
                            Switch {enabled:root.online;checked <=> root.trace;accessible-label:"Full Trace";toggled=>{root.apply(5,self.checked ? 1 : 0);}}
                        }
                        Tile {title:"Diagnostic reports";glyph:"\u{e8b7}";description:root.diagnostics;
                            Button {text:"Capture";enabled:root.online;clicked=>{root.action(1);}}
                            Button {text:"Open folder";clicked=>{root.action(2);}}
                        }
                        Note {text:"Local archive · up to 8 GiB. Recording stops when full.";}
                    }
                    if root.page==3: VerticalLayout {
                        spacing: 14px;
                        Rectangle {height: 6px;}
                        HorizontalLayout {height: 82px;spacing: 18px;alignment: start;
                            VerticalLayout {alignment:center;Brand {side:64px;}}
                            VerticalLayout {alignment:center;spacing: 3px;
                                Text {text:"Lutetium";font-size: 23px;font-weight:600;color:Palette.foreground;}
                                Note {text:"Version " + root.version + "   ·   Windows x64";}
                            }
                        }
                        Note {text:"Focus follows the pointer across your Windows desktop.";}
                        Tile {title:"GNU General Public License";description:"Version 3 only · Distributed without warranty.";glyph:"\u{e8a5}";
                            Button {text:"License";clicked=>{root.action(3);}}
                        }
                        Tile {title:"Third-party software";description:"Built with Rust, Slint, Winit and Windows APIs.";glyph:"\u{e943}";
                            Button {text:"Notices";clicked=>{root.action(4);}}
                        }
                    }
                    Rectangle {vertical-stretch:1;}
                }
            }
        }
    }
}
}
