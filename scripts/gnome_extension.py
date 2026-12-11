#!/usr/bin/env python3
"""Ativa/desativa uma extensão do GNOME Shell direto no gsettings.

Uso:
    gnome_extension.py enable <uuid>
    gnome_extension.py disable <uuid>

`enable` acrescenta o uuid a org.gnome.shell enabled-extensions e o tira de
disabled-extensions; `disable` só o tira de enabled-extensions. As demais
extensões são preservadas e rodar de novo não muda nada (idempotente).

Serve de alternativa a `gnome-extensions enable`, que falha no Wayland quando a
extensão acabou de ser copiada (o Shell em execução só a conhece após novo login).
"""

import sys

# Não deixa scripts/__pycache__ no repositório ao importar o módulo vizinho.
sys.dont_write_bytecode = True

from gnome_shortcut import (  # noqa: E402
    GSettingsError,
    gsettings,
    gvariant_str_list,
    parse_gvariant,
)

SCHEMA = "org.gnome.shell"


def get_list(key):
    value = parse_gvariant(gsettings("get", SCHEMA, key))
    if not isinstance(value, list):
        return []
    return [v for v in value if isinstance(v, str)]


def set_list(key, values):
    gsettings("set", SCHEMA, key, gvariant_str_list(values))


def enable(uuid):
    enabled = get_list("enabled-extensions")
    if uuid not in enabled:
        set_list("enabled-extensions", enabled + [uuid])
    disabled = get_list("disabled-extensions")
    if uuid in disabled:
        set_list("disabled-extensions", [u for u in disabled if u != uuid])
    try:
        if gsettings("get", SCHEMA, "disable-user-extensions") == "true":
            print(
                "aviso: as extensões de usuário estão desligadas "
                "(org.gnome.shell disable-user-extensions); ative-as no app Extensões.",
                file=sys.stderr,
            )
    except GSettingsError:
        pass


def disable(uuid):
    enabled = get_list("enabled-extensions")
    if uuid in enabled:
        set_list("enabled-extensions", [u for u in enabled if u != uuid])


def main(argv):
    try:
        if len(argv) == 3 and argv[1] == "enable":
            enable(argv[2])
        elif len(argv) == 3 and argv[1] == "disable":
            disable(argv[2])
        else:
            print(__doc__, file=sys.stderr)
            return 2
    except GSettingsError as exc:
        print(f"erro: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
