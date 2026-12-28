#!/bin/sh
# Shell dos testes: diz em que pasta abriu e devolve o que recebe.
# Com -c, -lc ou -ilc é o app rodando um comando: quem atende é o bash, sem os
# arquivos de início de quem está testando.
case "$1" in
    -*c)
        shift
        exec /bin/bash -c "$@"
        ;;
esac
echo "cwd=$(pwd)"
echo "porta=$PORTA"
exec cat
