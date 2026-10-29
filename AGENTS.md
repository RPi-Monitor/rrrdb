# Directives de Dépôt & Architecture pour Agents IA

Ce document décrit la structure globale du projet, l'emplacement des fichiers, et les consignes que toute IA (agent, assistant de code ou LLM) doit respecter lors du développement de cette crate Rust.

---

## 1. Structure du Dépôt

Le dépôt suit l'organisation standard de l'écosystème Rust enrichie d'un espace dédié au pilotage de l'IA et aux rapports d'analyse.

```text
rrrdb/
├── .github/                     # Configuration CI/CD (GitHub Actions)
├── docs/                        # Documentation technique & utilisateur
├── prompt-context/              # 🧠 Fichiers de pilotage et contexte de l'IA
│   ├── README.md                # Architecture globale & spécifications
│   ├── PLAN.md                  # Etapes ordonnées, tâches petites et critères d'acceptation.
│   ├── STRATEGIE_TESTS.md       # Définition opérationnelle des objectifs de couverture de code et de mutation à 100 %.
│   ├── CONTRAT_COMPATIBILITE.md # périmètre fonctionnel initial, comportement à caractériser et protocole de comparaison.
│   ├── PLAN_INTEGRATION_RUST_PERL_RPI_MONITOR.md  # stratégie de remplacement de librrd par notre crate
│   ├── current-task.md          # Tâche active & objectifs de la session
│   ├── decisions.md             # Registre des décisions d'architecture (ADR)
│   └── RULES.md                 # Règlements de qualité de code
├── reports/                     # 📊 Rapports de tests & analyses (à ignorer dans .gitignore)
│   ├── coverage/                # Rapports de couverture (cargo-llvm-cov)
│   └── mutation/                # Rapports de tests de mutation (cargo-mutants)
├── src/                         # Code source Rust
│   ├── lib.rs (ou main.rs)      # Point d'entrée du module / binaire
│   └── ...                      # Submodules
├── target/                      # Dossier généré par Cargo (à ignorer dans .gitignore)
├── tests/                       # Tests d'intégration Rust
├── AGENTS.md                    # Le présent fichier (consignes pour l'IA)
├── Cargo.toml                   # Configuration du projet Rust
├── Cargo.lock                   # Verrouillage des dépendances
├── VIBE_CODDING_REX.md          # REX sur mon usage des IAs - Sans interêt pour le developement : 🚫 Ne pas lire.
└── README.md                    # Présentation du projet
```

---

## 2. Emplacement des Éléments du Projet

| Élément                  | Emplacement       | Rôle / Format                                                                                     |
| :----------------------- | :---------------- | :------------------------------------------------------------------------------------------------ |
| **Pilotage IA**          | `prompt-context/` | Documents Markdown décrivant la feuille de route, la tâche courante et l'historique des choix.    |
| **Code source**          | `src/`            | Code Rust standard. N'utiliser aucun sous-dossier non conforme aux conventions Cargo.             |
| **Tests unitaires (UT)** | `src/`            | Écrits au sein même des modules concernés via des blocs `#[cfg(test)] mod tests`.                 |
| **Tests d'intégration**  | `tests/`          | Fichiers `.rs` indépendants testant les API publiques.                                            |
| **Rapports de tests**    | `reports/`        | Exclus du contrôle de version (`.gitignore`). Héberge les résultats de couverture et de mutation. |
| **Documentation**        | `docs/`           | Guides d'architecture, explications de conception et documentation générale.                      |

---

## 3. Consignes Générales pour l'Agent IA

1. **Prise de contexte obligatoire :**
   * Avant toute modification de code, lire `prompt-context/README.md` et `prompt-context/current-task.md`.
   * En cas de doute sur un choix technique, consulter `prompt-context/decisions.md`.
   * Ne pas modifier les fichiers dont le nom est écrit en MAJUSCULE dans `prompt-context` sans validation péalable de l'utilisateur.

2. **Règles de Code Rust :**
   * **Pas de `unwrap()` ou `expect()` imprudents :** Favoriser la gestion d'erreurs explicite via `Result` et le type `thiserror` ou `anyhow` selon le besoin.
   * **Clippy :** Tout le code généré doit passer `cargo clippy --all-targets -- -D warnings` sans aucune erreur ou avertissement.
   * **Formattage :** Exécuter `cargo fmt` sur le code modifié.

3. **Stratégie de Test :**
   * **Nouveau code = Tests associés :** Chaque nouvelle fonctionnalité doit être accompagnée de ses tests unitaires.
   * **Tests de mutation :** Vérifier que les assertions de tests couvrent bien la logique métier (robustesse face à `cargo-mutants`).

4. **Mise à jour du contexte après modification :**
   * À la fin d'une session ou d'une tâche importante, mettre à jour le fichier `prompt-context/current-task.md` pour indiquer l'état d'avancement et les prochaines étapes.