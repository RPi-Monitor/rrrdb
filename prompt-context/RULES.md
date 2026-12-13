# 🤖 Règles de développement et directives pour l'IA (Rust Project)

Ce document définit les règles in-négociables que l'IA doit suivre lors de l'écriture, de la modification ou de la refactorisation du code source de ce projet.

## 1. Qualité du code Rust (Idiomatic Rust)
- **Zéro `unwrap()` / `expect()` en production** : Interdit d'utiliser `.unwrap()` ou `.expect()` dans le code de la bibliothèque (`src/`). Utiliser systématiquement la propagation d'erreurs (`?`), des types `Result` / `Option` explicites, ou un pattern matching propre (`match` / `if let`). Les `unwrap()` sont tolérés uniquement dans les blocs de tests (`#[cfg(test)]`).
- **Gestion des erreurs propre** : Utiliser une enum `Error` dédiée (`thiserror` autorisé). Pas d'`anyhow` : c'est une bibliothèque, l'appelant (Rust ou FFI) doit pouvoir distinguer chaque erreur.
- **Gestion stricte de la mémoire** : Éviter les `.clone()` superflus. Préférer les emprunts (`&` et `&mut`) et respecter les règles du borrow checker de Rust. Si un `.clone()` est indispensable, justifier brièvement son utilité dans un commentaire.
- **Documentation du code public** : Tout type, structure, énumération, trait ou fonction publique (`pub`) doit être documenté avec des commentaires de documentation Rust (`///`), incluant si pertinent une section `Examples`.
- **Langue du code et des documents utilisateur** : commentaires de code (`//`, `///`, `//!`), messages d'erreur et documents destinés aux utilisateurs finaux (`README.md`, `docs/`) rédigés en **anglais**. Seuls les documents de pilotage IA (`AGENTS.md`, `prompt-context/`) restent en français (voir `AGENTS.md` §3.5).

## 2. Qualité et Sécurité
- **Pas de code mort (`dead_code`)** : Du code mort ne peut pas être couvert (objectif 100 %). Pas de `#[allow(dead_code)]` sans validation explicite de l'utilisateur.
- **Clippy compliant** : Le code généré doit compiler sans aucun avertissement de `cargo clippy`.
- **Typage fort** : Ne pas utiliser de types primitifs fourre-tout quand un type dédié ou un type-wrapper plus expressif peut garantir la sécurité au niveau de la compilation (ex: pattern *newtype*).

## 3. Tests et Robustesse
- **Tests unitaires associés** : Toute nouvelle fonction logique ou métier ajoutée dans `src/` doit s'accompagner de ses tests unitaires intégrés (`#[cfg(test)] mod tests`).
- **Testabilité** : Écrire du code modulaire et découplé pour faciliter les tests unitaires et le *mutation testing* (`cargo-mutants`).

## 4. Workflow de Validation pour l'IA
Cette liste est la référence unique des contrôles : les autres documents y renvoient.

Avant de valider une tâche, l'IA doit s'assurer que les contrôles suivants passent avec succès :
1. `cargo fmt --check` (Formatage correct ; en cas d'échec, lancer `cargo fmt`)
2. `cargo clippy --all-targets -- -D warnings` (Aucun warning clippy)
3. `cargo test` (Tous les tests passent)
4. Couverture à 100 % selon `STRATEGIE_TESTS.md` §2
5. Aucun mutant survivant non trié selon `STRATEGIE_TESTS.md` §3

Les commandes exactes des contrôles 4 et 5, vérifiées en P10 (toolchain 1.97.1), passent par un script unique qui génère aussi les pages HTML de visualisation :
4. `./scripts/generate-reports.sh` — couverture **combinée multi-largeurs** (ADR-013) : run hôte `cargo +nightly llvm-cov --branch --all-targets --html --output-dir reports/coverage/html` (page `reports/coverage/html/index.html`) puis `report --branch --lcov` → `reports/coverage/lcov.x86_64.info` ; run proxy 32 bits `cargo +nightly llvm-cov --branch --all-targets --target i686-unknown-linux-gnu --lcov` → `reports/coverage/lcov.i686.info` ; merge (max par ligne/branche, `scripts/merge-lcov.awk`) → `reports/coverage/lcov.info`, **métrique de référence** à 100 % lignes/régions/branches sans exclusion (cargo-llvm-cov 0.9.1 ; branches mesurées sur nightly — voir `STRATEGIE_TESTS.md` §2)
5. `./scripts/generate-reports.sh` — mutation : `cargo mutants --output reports/mutation` puis `python3 scripts/render_reports_html.py` (page `reports/mutation/index.html`, cargo-mutants 27.1.0) ; page d'entrée de tous les rapports : `reports/index.html`

## 5. Workflow de commit
- Aucun commit sans accord explicite préalable de l'utilisateur.
- Avant chaque demande de commit, l'IA explique ce qui a été fait (fichiers, nature du changement).
- Commits petits et atomiques : une unité logique par commit, jamais de commit fourre-tout.
- **Commit de clôture** : la réponse `VALIDÉ Pxx` vaut accord explicite pour un unique commit atomique limité à `prompt-context/roadmap.md` : retirer l'étape validée et désigner la prochaine étape active. Message normalisé : `docs: close Pxx in roadmap (Pxx)`. Tout autre commit reste soumis à l'accord préalable individuel.

## 6. Style de communication de l'IA
- Ne pas récrire l'intégralité d'un fichier s'il est grand : fournir uniquement les blocs modifiés ou les fonctions concernées avec un contexte clair, sauf demande explicite de réécriture complète.
- Être explicite sur les choix d'architecture ou les dépendances tierces ajoutées dans `Cargo.toml`.