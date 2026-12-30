# Regras do projeto

## Branches e PRs

- Crie a branch a partir da `dev` e abra o PR sempre para a `dev`: `gh pr create --base dev`.
- Nunca abra PR nem faça push direto para a `main`. Ela só recebe a `dev`, por um PR que a pessoa pede.
- Não crie tags nem releases à mão. Quando a `dev` sobe para a `main` com uma versão nova no `Cargo.toml`, o GitHub gera os pacotes e publica.
- Mudança que quem usa percebe entra no `CHANGELOG.md`.

O passo a passo de uma versão está no [CONTRIBUTING.md](CONTRIBUTING.md#publicar-uma-versão).

## Antes do PR

- `cargo fmt --all` e `cargo test`.
- O que depende do sistema fica em `src/sys/`, com a versão do Linux e a do Windows.
