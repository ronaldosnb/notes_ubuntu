#!/usr/bin/env python3
"""Gerencia o atalho de teclado personalizado do GNOME usado pelo Notes Ubuntu.

Uso:
    gnome_shortcut.py install <nome> <comando> <atalho>
    gnome_shortcut.py remove <nome>

Preserva os demais atalhos personalizados. É idempotente: se já existir um
atalho com o mesmo nome, ele é atualizado no lugar; caso contrário, usa o
primeiro caminho customN livre e o acrescenta à lista.
"""

import ast
import subprocess
import sys

SCHEMA = "org.gnome.settings-daemon.plugins.media-keys"
KEY = "custom-keybindings"
ITEM_SCHEMA = SCHEMA + ".custom-keybinding"
BASE_PATH = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/"


class GSettingsError(Exception):
    pass


def gsettings(*args):
    try:
        res = subprocess.run(
            ["gsettings", *args], capture_output=True, text=True, check=False
        )
    except FileNotFoundError as exc:
        raise GSettingsError("gsettings não encontrado") from exc
    if res.returncode != 0:
        raise GSettingsError(res.stderr.strip() or f"gsettings {' '.join(args)} falhou")
    return res.stdout.strip()


def parse_gvariant(text):
    """Converte a saída de `gsettings get` (string ou lista de strings) em Python."""
    text = text.strip()
    # Prefixos de tipo como "@as []" ou "@s ''".
    if text.startswith("@"):
        text = text.split(" ", 1)[1] if " " in text else ""
    if not text:
        return None
    try:
        return ast.literal_eval(text)
    except (ValueError, SyntaxError):
        return None


def gvariant_str(value):
    escaped = value.replace("\\", "\\\\").replace("'", "\\'")
    return "'" + escaped + "'"


def gvariant_str_list(values):
    return "[" + ", ".join(gvariant_str(v) for v in values) + "]"


def item(path):
    return f"{ITEM_SCHEMA}:{path}"


def get_list():
    value = parse_gvariant(gsettings("get", SCHEMA, KEY))
    if not isinstance(value, list):
        return []
    return [p for p in value if isinstance(p, str)]


def get_field(path, field):
    try:
        value = parse_gvariant(gsettings("get", item(path), field))
    except GSettingsError:
        return None
    return value if isinstance(value, str) else None


def find_by_name(paths, name):
    return [p for p in paths if get_field(p, "name") == name]


def install(name, command, binding):
    paths = get_list()
    matches = find_by_name(paths, name)

    for p in paths:
        if p not in matches and get_field(p, "binding") == binding:
            print(
                f"aviso: o atalho {binding} já é usado por "
                f"\"{get_field(p, 'name') or p}\"",
                file=sys.stderr,
            )

    if matches:
        path = matches[0]
        new_list = None
    else:
        n = 0
        while f"{BASE_PATH}custom{n}/" in paths:
            n += 1
        path = f"{BASE_PATH}custom{n}/"
        new_list = paths + [path]

    # Preenche a entrada antes de incluí-la na lista para que o
    # settings-daemon nunca veja uma entrada incompleta.
    gsettings("set", item(path), "name", gvariant_str(name))
    gsettings("set", item(path), "command", gvariant_str(command))
    gsettings("set", item(path), "binding", gvariant_str(binding))
    if new_list is not None:
        gsettings("set", SCHEMA, KEY, gvariant_str_list(new_list))
    print(path)


def remove(name):
    paths = get_list()
    matches = find_by_name(paths, name)
    if not matches:
        return
    gsettings("set", SCHEMA, KEY, gvariant_str_list([p for p in paths if p not in matches]))
    for p in matches:
        for field in ("name", "command", "binding"):
            try:
                gsettings("reset", item(p), field)
            except GSettingsError:
                pass
        print(p)


def main(argv):
    try:
        if len(argv) == 5 and argv[1] == "install":
            install(argv[2], argv[3], argv[4])
        elif len(argv) == 3 and argv[1] == "remove":
            remove(argv[2])
        else:
            print(__doc__, file=sys.stderr)
            return 2
    except GSettingsError as exc:
        print(f"erro: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
