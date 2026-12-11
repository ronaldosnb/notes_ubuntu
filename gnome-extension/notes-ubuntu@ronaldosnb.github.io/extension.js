// Notes Ubuntu: ícone na barra superior do GNOME Shell.
//
// Um clique com o botão principal abre/fecha a janela do app (roda o
// lançador, que sem argumentos alterna a janela e inicia o app se preciso).
// Não há menu: botões do meio e direito não fazem nada.

import Atk from 'gi://Atk';
import Clutter from 'gi://Clutter';
import Gio from 'gi://Gio';
import GioUnix from 'gi://GioUnix';
import GLib from 'gi://GLib';
import GObject from 'gi://GObject';
import Shell from 'gi://Shell';
import St from 'gi://St';

import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import * as PanelMenu from 'resource:///org/gnome/shell/ui/panelMenu.js';

const APP_NAME = 'Notes Ubuntu';
const DESKTOP_ID = 'io.github.ronaldosnb.NotesUbuntu.desktop';
const BIN_NAME = 'notes-ubuntu';

// Lançador do app: o .desktop instalado (Exec = caminho absoluto, sem
// argumentos) ou, se ele não existir, o binário com --toggle.
function findLauncher() {
    const desktop = GioUnix.DesktopAppInfo.new(DESKTOP_ID);
    if (desktop)
        return desktop;

    let bin = GLib.build_filenamev([GLib.get_home_dir(), '.local', 'bin', BIN_NAME]);
    if (!GLib.file_test(bin, GLib.FileTest.IS_EXECUTABLE))
        bin = GLib.find_program_in_path(BIN_NAME);
    if (!bin)
        return null;

    return Gio.AppInfo.create_from_commandline(
        `${GLib.shell_quote(bin)} --toggle`, APP_NAME,
        Gio.AppInfoCreateFlags.SUPPORTS_STARTUP_NOTIFICATION);
}

// A janela do app está aberta? (Janela oculta pelo GTK sai da lista.)
function appHasWindow() {
    const app = Shell.AppSystem.get_default().lookup_app(DESKTOP_ID);
    return (app?.get_windows().length ?? 0) > 0;
}

function toggleApp() {
    try {
        const launcher = findLauncher();
        if (!launcher) {
            console.error(`${APP_NAME}: lançador ${DESKTOP_ID} e binário ${BIN_NAME} não encontrados`);
            return;
        }
        // Ao abrir, o contexto do Shell gera um token de ativação para a
        // janela receber o foco no Wayland. Ao fechar não é preciso: um token
        // não usado deixaria uma "inicialização" pendente (cursor ocupado).
        const context = appHasWindow()
            ? null
            : global.create_app_launch_context(global.get_current_time(), -1);
        launcher.launch([], context);
    } catch (e) {
        console.error(`${APP_NAME}: falha ao abrir/fechar o app: ${e}`);
    }
}

const NotesButton = GObject.registerClass(
class NotesButton extends PanelMenu.Button {
    _init(iconPath) {
        // dontCreateMenu = true: sem menu (PopupDummyMenu).
        super._init(0.5, APP_NAME, true);
        this.accessible_role = Atk.Role.PUSH_BUTTON;

        this.add_child(new St.Icon({
            // Nome terminado em "-symbolic.svg": o St recolore com a cor do painel.
            gicon: Gio.icon_new_for_string(iconPath),
            style_class: 'system-status-icon',
        }));

        // Mesmo idioma dos botões do painel no Shell 50 (Clutter.ClickGesture,
        // reconhecido ao soltar; também cobre toque).
        const click = new Clutter.ClickGesture();
        click.connect('recognize', gesture => {
            const button = gesture.get_button();
            if (button === Clutter.BUTTON_MIDDLE || button === Clutter.BUTTON_SECONDARY)
                return;
            toggleApp();
        });
        this.add_action(click);
    }

    vfunc_key_release_event(event) {
        const symbol = event.get_key_symbol();
        if (symbol === Clutter.KEY_Return || symbol === Clutter.KEY_KP_Enter ||
            symbol === Clutter.KEY_space) {
            toggleApp();
            return Clutter.EVENT_STOP;
        }
        return Clutter.EVENT_PROPAGATE;
    }
});

export default class NotesUbuntuExtension extends Extension {
    enable() {
        this._button = new NotesButton(`${this.path}/icons/notes-ubuntu-symbolic.svg`);
        Main.panel.addToStatusArea(this.uuid, this._button, 0, 'right');
    }

    disable() {
        this._button?.destroy();
        this._button = null;
    }
}
