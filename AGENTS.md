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
   * Ne réaliser qu'une seule étape de `PLAN.md`, en suivant la « Règle de conduite du developpement».
   * Après le rapport d'étape, s'arrêter et attendre la réponse explicite `VALIDÉ` avant de commencer l'étape suivante.

3. **Règles de code et de test :**
   * Règles de code et commandes de validation : `prompt-context/RULES.md` (seule référence).
   * Objectifs de couverture et de mutation : `prompt-context/STRATEGIE_TESTS.md`.

4. **Mise à jour du contexte après modification :**
   * À la fin de chaque étape validée (`VALIDÉ`), mettre à jour le fichier `prompt-context/current-task.md` (état « terminée », prochaine étape) et la livrer via le commit de clôture prévu par `PLAN.md` (règle de conduite, étape 4) et `RULES.md` §5.

5. **Langue :**
   * Interaction avec l'IA et documents de pilotage (`prompt-context/`, le présent fichier) : **français**.
   * Commentaires de code, messages d'erreur et documents destinés aux utilisateurs finaux du crate (`README.md`, `docs/`) : **anglais**.

6. **Préfixe `rtk` pour les commandes shell :**
   * Toujours préfixer les commandes shell avec `rtk` lorsque c'est pertinent (ex. `rtk git status`, `rtk ls`, `rtk grep`, `rtk diff`, `rtk read <fichier>`) afin de compacter la sortie et économiser les tokens dans le contexte du LLM.
   * Le hook `rtk-rewrite` (`~/.vibe/hooks.toml`) est configuré pour intercepter les appels `bash` ; en cas de doute, utiliser `rtk` explicitement.

## Règle de conduite du developpement (COMMENCE / DEMARRE / COMMIT / VALIDÉ)

Pour chaque sous-étape :

1. **COMMENCE + Présentation + DEMARRE** : A la réception de `COMMENCE`, l'IA présente l'objectif, les fichiers qui seront créés/modifiés et la façon de vérifier le résultat, puis demande explicitement `DEMARRE`. Aucun travail ne commence avant cette autorisation.
2. **Développement** : après `DEMARRE`, l'IA effectue la sous-étape. Avant chaque commit, elle explique ce qui a été fait et demande l'accord explicite de l'utilisateur. 
3. **Commit** : A la réception de `COMMIT`, l'IA  effectue les commits sont petits et atomiques (une unité logique par commit). C'est L'IA qui décide quoi commiter et quand. Il peut y avoir plusieurs commit dans une séance de developpement.
4. **Tests + VALIDÉ** : l'IA exécute les tests pertinents, présente les résultats ainsi que le diff (contenu du rapport : `STRATEGIE_TESTS.md` §8), explique les choix en langage clair, les limites et les éventuels écarts, puis demande `VALIDÉ`.
5. **Clôture** : uniquement après `VALIDÉ`, l'IA met à jour `current-task.md` (étape suivante, état « terminée », dernière étape validée, prochaine action) et consigne les décisions dans `decisions.md` si applicable. La mise à jour de `current-task.md` fait l'objet d'un **commit de clôture dédié et atomique** (un seul fichier, message normalisé `docs: close Pxx in current-task (Pxx)`) ; la réception de `VALIDÉ` vaut accord pour ce commit précis. Aucune modification de `current-task.md` en dehors de la réception d'un `VALIDÉ`.

Si un critère échoue, la tâche reste ouverte. Il faut corriger ou revenir sur la décision précédente plutôt que de passer à l'étape suivante. Un changement de conception exige une décision explicite et une mise à jour des documents.

### Convention de commit

Privilégier un commit par sous-étape acceptée, par exemple :

- `docs: characterize javascriptrrd reader contract (P00)`
- `test: characterize unknown updates (P43)`
- `feat: validate data-source specification (P20)`
- `docs: close P02 in current-task (P02)` — commit de clôture : un seul fichier (`prompt-context/current-task.md`), déclenché par `VALIDÉ`

Un commit ne doit pas mêler plusieurs étapes non liées. Toute exception est expliquée dans le résumé de livraison.