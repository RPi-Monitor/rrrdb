# 🤖 Règles de développement et directives pour l'IA (Rust Project)

Ce document définit les règles in-négociables que l'IA doit suivre lors de l'écriture, de la modification ou de la refactorisation du code source de ce projet.

## 1. Qualité du code Rust (Idiomatic Rust)
- **Zéro `unwrap()` / `expect()` en production** : Interdit d'utiliser `.unwrap()` ou `.expect()` dans le code de la bibliothèque (`src/`). Utiliser systématiquement la propagation d'erreurs (`?`), des types `Result` / `Option` explicites, ou un pattern matching propre (`match` / `if let`). Les `unwrap()` sont tolérés uniquement dans les blocs de tests (`#[cfg(test)]`).
- **Gestion des erreurs propre** : Utiliser une enum `Error` dédiée (`thiserror` autorisé). Pas d'`anyhow` : c'est une bibliothèque, l'appelant (Rust ou FFI) doit pouvoir distinguer chaque erreur.
- **Gestion stricte de la mémoire** : Éviter les `.clone()` superflus. Préférer les emprunts (`&` et `&mut`) et respecter les règles du borrow checker de Rust. Si un `.clone()` est indispensable, justifier brièvement son utilité dans un commentaire.
- **Documentation du code public** : Tout type, structure, énumération, trait ou fonction publique (`pub`) doit être documenté avec des commentaires de documentation Rust (`///`), incluant si pertinent une section `Examples`.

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

Les commandes exactes des contrôles 4 et 5 sont vérifiées puis inscrites ici en P10.

## 5. Workflow de commit
- Aucun commit sans accord explicite préalable de l'utilisateur.
- Avant chaque demande de commit, l'IA explique ce qui a été fait (fichiers, nature du changement).
- Commits petits et atomiques : une unité logique par commit, jamais de commit fourre-tout.
- **Commit de clôture** : la réponse `VALIDÉ Pxx` vaut accord explicite pour un unique commit atomique limité à `prompt-context/current-task.md` (passage de l'étape à « terminée »), avec le message normalisé `docs: close Pxx in current-task (Pxx)`. Tout autre commit reste soumis à l'accord préalable individuel.

## 6. Style de communication de l'IA
- Ne pas récrire l'intégralité d'un fichier s'il est grand : fournir uniquement les blocs modifiés ou les fonctions concernées avec un contexte clair, sauf demande explicite de réécriture complète.
- Être explicite sur les choix d'architecture ou les dépendances tierces ajoutées dans `Cargo.toml`.