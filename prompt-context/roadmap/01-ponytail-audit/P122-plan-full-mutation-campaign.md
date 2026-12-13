# P122 — Campagne complète de mutation et clôture Ponytail

**État initial :** à préparer.

## Objectif

Exécuter la campagne complète de mutation et la génération complète des rapports après la fin des remédiations Ponytail (`P104`–`P121`), pendant lesquelles la vérification de mutation est ciblée par étape sur les fichiers `src/*.rs` modifiés (ADR-034).

## Plan de travail

Lancer `./scripts/generate-reports.sh` (couverture combinée x86_64 + i686 et campagne complète `cargo mutants`) ainsi que `./scripts/run-mutants-i686.sh` si `src/format.rs` a été modifié ; tuer tout mutant pertinent apparu entre-temps et mettre à jour de façon groupée les coordonnées des équivalents documentés dans `prompt-context/decisions.md` jusqu’à ce que la porte de triage passe en exit 0.

## Acceptation

`./scripts/generate-reports.sh` termine avec un code de retour 0 : couverture combinée de production à 100 % (lignes et branches) et 0 mutant survivant non trié sur l’ensemble du crate.
