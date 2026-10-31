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
│   ├── README.md                # Vue d'ensemble : objectif, hypothèses, références, critères de succès
│   ├── PLAN.md                  # Etapes ordonnées et critères d'acceptation.
│   ├── STRATEGIE_TESTS.md       # Définition opérationnelle des objectifs de couverture de code et de mutation à 100 %.
│   ├── CONTRAT_COMPATIBILITE.md # périmètre fonctionnel initial, comportement à caractériser et protocole de comparaison.
│   ├── INVENTAIRE_P00.md        # Inventaire de référence du lecteur cible (javascriptrrd) et des profils de fichiers.
│   ├── current-task.md          # Tâche active & objectifs de la session
│   ├── decisions.md             # Registre des décisions d'architecture (ADR)
│   └── RULES.md                 # Règlements de qualité de code
├── reports/                     # 📊 Rapports de tests & analyses (à ignorer dans .gitignore)
│   ├── coverage/                # Rapports de couverture (cargo-llvm-cov)
│   └── mutation/                # Rapports de tests de mutation (cargo-mutants)
├── src/                         # Code source Rust
│   ├── lib.rs                   # Point d'entrée de la bibliothèque
│   └── ...                      # Submodules
├── target/                      # Dossier généré par Cargo (à ignorer dans .gitignore)
├── tests/                       # Tests d'intégration Rust
│   ├── integration/             # Integration tests
│   └── fuzz/                    # Cibles de fuzzing cargo-fuzz (créé en P61)
├── AGENTS.md                    # Le présent fichier (consignes pour l'IA)
├── Cargo.toml                   # Configuration du projet Rust
├── Cargo.lock                   # Verrouillage des dépendances
├── rust-toolchain.toml          # Version de Rust épinglée (créé en P10)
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
   * Avant toute modification, lire `prompt-context/README.md`, `prompt-context/PLAN.md`, `prompt-context/RULES.md` et `prompt-context/current-task.md`.
   * Avant d'écrire des tests, lire `prompt-context/STRATEGIE_TESTS.md`.
   * Lire les documents de référence que cite l'étape active (`CONTRAT_COMPATIBILITE.md`, `INVENTAIRE_P00.md`).
   * En cas de doute sur un choix technique, consulter `prompt-context/decisions.md`.
   * Ne pas modifier les fichiers dont le nom est écrit en MAJUSCULE dans `prompt-context` sans validation préalable de l'utilisateur.

2. **Une étape à la fois :**
   * Ne réaliser qu'une seule étape de `PLAN.md`, en suivant sa « Règle de conduite ».
   * Après le rapport d'étape, s'arrêter et attendre la réponse explicite `VALIDÉ Pxx` avant de commencer l'étape suivante.

3. **Règles de code et de test :**
   * Règles de code et commandes de validation : `prompt-context/RULES.md` (seule référence).
   * Objectifs de couverture et de mutation : `prompt-context/STRATEGIE_TESTS.md`.

4. **Mise à jour du contexte après modification :**
   * À la fin de chaque étape validée (`VALIDÉ Pxx`), mettre à jour le fichier `prompt-context/current-task.md` (état « terminée », prochaine étape) et la livrer via le commit de clôture prévu par `PLAN.md` (règle de conduite, étape 4) et `RULES.md` §5.

5. **Langue :**
   * Interaction avec l'IA et documents de pilotage (`prompt-context/`, le présent fichier) : **français**.
   * Commentaires de code, messages d'erreur et documents destinés aux utilisateurs finaux du crate (`README.md`, `docs/`) : **anglais**.