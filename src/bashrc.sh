# Gerado pelo Enxame para as abas "Terminal". Carrega o seu ~/.bashrc e só
# troca o \w do prompt: a cópia de trabalho aparece como a pasta do projeto.
[ -f ~/.bashrc ] && . ~/.bashrc
declare +x ENXAME_DIR ENXAME_PROJECT
__enxame_w() {
    local status=$? dir=$PWD
    case $dir/ in "$ENXAME_DIR"/*) dir=$ENXAME_PROJECT${dir#"$ENXAME_DIR"} ;; esac
    case $dir/ in "$HOME"/*) dir="~${dir#"$HOME"}" ;; esac
    printf %s "$dir"
    return $status
}
PS1=${PS1//'\w'/'$(__enxame_w)'}
