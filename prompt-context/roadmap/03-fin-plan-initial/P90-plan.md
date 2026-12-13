# P90 — Build et paquet reproductibles

**État initial :** à préparer.

## Objectif

Reprendre les critères de l’étape initiale, les vérifier contre l’état actuel du dépôt, puis réaliser uniquement cette étape.

## Plan de travail

### P90 — Build et paquet reproductibles

Construire le crate pour chaque architecture cible de façon reproductible (`Cargo.lock`, `rust-toolchain.toml`) et documenter la procédure de lecture des fichiers produits par `javascriptrrd`.

**Tests :** build reproductible sur une machine propre, vérification qu'aucun compilateur ni `rrdtool`/`librrd` n'est requis au runtime, et lecture d'un fichier produit par le lecteur cible.  
**Acceptation humaine :** les artefacts sont produits aux bons emplacements et la compatibilité lecteur est démontrée.

## Acceptation

La décision et le périmètre sont explicités, les critères de vérification sont satisfaits, et l'utilisateur valide l'étape avant son retrait de `roadmap.md`. Une proposition d'audit peut être écartée ou reportée si les éléments recueillis le justifient et si l'utilisateur l'accepte.
