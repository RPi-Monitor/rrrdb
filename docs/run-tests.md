# Exécuter les tests de rrrdb

## Prérequis

- Rust stable (`rustup`, toolchain par défaut)
- `rrdtool` installé sur la machine de test — utilisé **uniquement comme oracle**
  dans les tests d'intégration, jamais comme dépendance d'exécution du crate
  (ADR-001)
- Docker avec BuildKit pour les tests multi-architectures

## Tous les tests en une commande

```sh
./run-tests.sh                # tests locaux + tests Docker multi-arch
./run-tests.sh --skip-docker  # tests locaux uniquement (rapide)
```

Le script exécute `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`,
`cargo test`, puis les tests Docker multi-architectures (amd64, arm64, arm/v7),
et **affiche le rapport uniquement sur stdout** (aucun fichier `.md` n'est
enregistré dans `reports/`). Code de sortie : 0 si tout passe, 1 sinon.

**Cache Docker :** les images d'environnement `rrrdb-env:*` ne sont rebuildées
que si `tests/docker/Dockerfile` change (hash dans `reports/.docker-env-hash`).
Le code source étant monté en volume, **aucun rebuild n'est nécessaire quand le
code change**.

## Tests en local (x86_64) à la main

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

`cargo test` exécute :

- les tests unitaires de `src/lib.rs` ;
- les tests d'intégration de `tests/integration/` (point d'entrée
  `tests/integration/main.rs`), dont la vérification du fichier généré par
  l'oracle `rrdtool info`.

## Tests multi-architectures (x86_64, arm64, armhf)

Le format RRD reprend le layout C natif (taille de `long`, alignement,
endianness — ADR-007). Chaque architecture produit donc un layout binaire
différent, qu'il faut valider séparément.

`./run-tests.sh` gère cela automatiquement :

1. **Image d'environnement** (`rrrdb-env:amd64|arm64|armhf`) : construite une
   seule fois par architecture à partir de `tests/docker/Dockerfile` (Debian +
   `rrdtool` + Rust), et seulement si le `Dockerfile` change. Le code source
   n'est **pas** copié dans l'image.
2. **Tests** : `docker run --platform <p> -v "$PWD:/rrrdb" rrrdb-env:<tag>` monte
   le dépôt courant en volume et exécute `cargo fmt --check`, `cargo clippy
   --all-targets -- -D warnings` et `cargo test` dans l'architecture cible.
   `target/` est un volume nommé séparé (pas de pollution du dépôt hôte, cache
   de compilation conservé).

Sous `linux/arm64` et `linux/arm/v7`, l'exécution passe par QEMU (binfmt) :
la compilation et les tests tournent dans l'architecture émulée, avec le
`rrdtool` de la même architecture comme oracle.

> Note : les builds ARM via QEMU sont lents (quelques minutes). En CI, préférer
> un runner `arm64` natif et QEMU uniquement pour `armhf`.
