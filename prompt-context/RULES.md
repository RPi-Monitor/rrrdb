# 🤖 Règles de développement et directives pour l'IA (Rust Project)

Ce document définit les règles in-négociables que l'IA doit suivre lors de l'écriture, de la modification ou de la refactorisation du code source de ce projet.

## 1. Qualité du code Rust (Idiomatic Rust)
- **Zéro `unwrap()` / `expect()` en production** : Interdit d'utiliser `.unwrap()` ou `.expect()` dans le code de la bibliothèque (`src/`). Utiliser systématiquement la propagation d'erreurs (`?`), des types `Result` / `Option` explicites, ou un pattern matching propre (`match` / `if let`). Les `unwrap()` sont tolérés uniquement dans les blocs de tests (`#[cfg(test)]`).
- **Gestion des erreurs propre** : Utiliser des enums d'erreurs personnalisées (ex: via `thiserror` ou `anyhow` selon le cas d'usage défini dans l'architecture).
- **Gestion stricte de la mémoire** : Éviter les `.clone()` superflus. Préférer les emprunts (`&` et `&mut`) et respecter les règles du borrow checker de Rust. Si un `.clone()` est indispensable, justifier brièvement son utilité dans un commentaire.
- **Documentation du code public** : Tout type, structure, énumération, trait ou fonction publique (`pub`) doit être documenté avec des commentaires de documentation Rust (`///`), incluant si pertinent une section `Examples`.

## 2. Qualité et Sécurité
- **Pas de code mort (`dead_code`)** : Ne pas laisser de fonctions ou de variables non utilisées sans l'attribut explicite `#[allow(dead_code)]` et un commentaire explicatif.
- **Clippy compliant** : Le code généré doit compiler sans aucun avertissement de `cargo clippy`.
- **Typage fort** : Ne pas utiliser de types primitifs fourre-tout quand un type dédié ou un type-wrapper plus expressif peut garantir la sécurité au niveau de la compilation (ex: pattern *newtype*).

## 3. Tests et Robustesse
- **Tests unitaires associés** : Toute nouvelle fonction logique ou métier ajoutée dans `src/` doit s'accompagner de ses tests unitaires intégrés (`#[cfg(test)] mod tests`).
- **Testabilité** : Écrire du code modulaire et découplé pour faciliter les tests unitaires et le *mutation testing* (`cargo-mutants`).

## 4. Workflow de Validation pour l'IA
Avant de valider une tâche, l'IA doit s'assurer que les commandes suivantes passent avec succès :
1. `cargo fmt --check` (Formatage correct)
2. `cargo clippy --all-targets -- -D warnings` (Aucun warning clippy)
3. `cargo test` (Tous les tests passent)

## 5. Style de communication de l'IA
- Ne pas récrire l'intégralité d'un fichier s'il est grand : fournir uniquement les blocs modifiés ou les fonctions concernées avec un contexte clair, sauf demande explicite de réécriture complète.
- Être explicite sur les choix d'architecture ou les dépendances tierces ajoutées dans `Cargo.toml`.