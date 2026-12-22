# Directives de dépôt et d’architecture pour les agents IA

Ce document décrit l’organisation du dépôt et les consignes applicables à toute IA intervenant sur le crate Rust `rrrdb`.

## 1. Projet

`rrrdb` est une bibliothèque Rust pure (std-only, sans FFI, sans `rrdtool` à l’exécution) qui crée et met à jour des fichiers RRD au format standard `0003`. Sur le périmètre supporté, un fichier produit par `rrrdb` ne doit pas pouvoir être distingué de celui produit par l’oracle RRDtool 1.11.0 par les mêmes opérations ; les différences acceptées sont documentées dans `docs/differential-tests.md`. Le portage Rust complet de RPi-Monitor est un projet séparé qui liera `rrrdb` statiquement ; `javascriptrrd` (RPi-Monitor 2.13) est le consommateur cible des fichiers.

Objectifs permanents : couverture 100 % (lignes/régions/branches) et mutation testing 100 % sur les mutants éligibles non équivalents. Tous les types de sources de données RRDtool sont visés, ajoutés progressivement ; les plateformes supportées sont Linux x86_64, i686, arm64 et armhf.

## 2. Structure du dépôt

```text
rrrdb/
├── .github/workflows/           # CI (ci.yml) + CI image publication (ci-image.yml)
├── docker/ci/Dockerfile         # CI environment image (published to GHCR)
├── docs/
│   ├── adr/                     # Décisions d’architecture (0001-…)
│   ├── agents/                  # Conventions des skills (issues, triage, domaine)
│   ├── differential-tests.md    # Protocole différentiel et différences acceptées
│   ├── javascriptrrd-compat.md  # Compatibilité javascriptrrd
│   ├── mutation-triage.md       # Registre de triage des mutants
│   ├── oracle-notes.md          # Faits vérifiés contre l’oracle RRDtool
│   ├── implementation-notes.md  # Notes d’implémentation (bornes ressources)
│   ├── portability-resources.md # Portabilité et ressources
│   ├── run-tests.md             # Prérequis et commandes de test
│   ├── testing-strategy.md      # Objectifs de tests, couverture et mutation
│   └── update-integrity.md      # Garanties et limites d’intégrité
├── reports/                     # Rapports générés, ignorés par Git
├── scripts/                     # Scripts de rapport, couverture, mutants, triage
├── src/                         # Code Rust
├── tests/                       # Tests unitaires et d’intégration
├── AGENTS.md                    # Présentes directives
├── CODING_STANDARDS.md          # Règles de code non négociables
├── GLOSSARY.md                  # Vocabulaire du domaine
├── README.md
└── Cargo.toml
```

## 3. Prise de contexte obligatoire

- Avant toute modification, lire `GLOSSARY.md`, les ADR de `docs/adr/` applicables, `CODING_STANDARDS.md` et `docs/testing-strategy.md`.
- Avant d’écrire des tests, lire `docs/testing-strategy.md` et, si le format ou le moteur d’update est concerné, `docs/differential-tests.md` et `docs/oracle-notes.md`.
- Le suivi du travail est dans GitHub Issues ; il n’existe plus de roadmap ni de plans locaux dans le dépôt.

## 4. Travail piloté par les issues et les skills

- Le travail suit le modèle de Matt Pocock : les issues GitHub sont la source unique du suivi, et les skills s’invoquent par mention (`@implement`, `@code-review`, `@grill-with-docs`, etc.).
- Traiter une issue à la fois, dans l’ordre de ses dépendances (`blocked-by`). Ne pas commencer une issue bloquée.
- Ne pas créer de nouveaux identifiants `Pxxx` ; les mentions `Pxxx` encore présentes dans le code, les tests et les documents historiques sont conservées telles quelles (nettoyage opportuniste seulement).
- Une recommandation d’audit ne vaut pas ordre de modifier le code : vérifier le constat, présenter les options et demander une décision lorsqu’un point est discutable ou hors périmètre.
- Les simplifications de code déjà décidées sont hors du périmètre documentaire : elles font l’objet de tickets dédiés.

## 5. Règles de code, tests et validation

- Les règles de code sont définies dans `CODING_STANDARDS.md`.
- Les objectifs et la procédure de tests, de couverture et de mutation sont définis dans `docs/testing-strategy.md`.
- Respecter les couches, interfaces, conventions et pratiques de test déjà présentes dans le dépôt.
- Chaque ticket modifiant `src/*.rs` exécute au minimum `cargo fmt --check`, `cargo clippy --all-targets --all-features -- -D warnings`, `cargo test` et la couverture combinée (100 % production).
- Les tests de mutation ne font pas partie du développement courant : la campagne complète x86_64 et la campagne i686 scopée tournent chaque nuit en CI, et sur demande expresse (`workflow_dispatch` ou scripts locaux avec `--mutation`), avec triage dans `docs/mutation-triage.md`. Ne pas lancer `cargo mutants` par défaut pendant le développement.
- Un test doit échouer sans le comportement visé et vérifier l’état attendu, pas seulement l’absence de panique. Pour un comportement concurrent, provoquer un **instantané périmé** (fichier relu puis réécrit) plutôt qu’une course entre threads, pour rester déterministe.
- La documentation et le test du même commit disent la même chose : une garantie écrite dans `docs/` est vérifiée par un test du commit.

## 6. Langue et commandes shell

- Interaction avec l’utilisateur et documents de pilotage (`AGENTS.md`, consignes) : français.
- Code, commentaires de code, messages d’erreur et documentation de référence (`README.md`, `docs/`, `GLOSSARY.md`, `CODING_STANDARDS.md`) : anglais.
- Préfixer les commandes shell avec `rtk` lorsque c’est pertinent (ex. `rtk git status`, `rtk ls`, `rtk grep`, `rtk diff`).

## 7. ADR avant rédaction

Toute décision d’architecture consignée dans `docs/adr/` suit deux validations distinctes :

1. **Explication** : la décision est présentée en langage clair — problème posé, options comparées, choix retenu, pourquoi, conséquences et risques, alternative écartée. L’utilisateur doit pouvoir se faire un avis avant de décider.
2. **Validation du texte** : le texte complet de l’ADR est présenté à l’utilisateur avant toute écriture dans `docs/adr/`. Aucune entrée n’est créée ou modifiée avant cette validation explicite du texte.

Un accord sur le principe ne vaut pas validation du texte. Chaque décision occupe un fichier `docs/adr/NNNN-titre-court.md` (numéro à 4 chiffres, jamais renuméroté, une décision par fichier) au format bref des ADR existantes. Les preuves de triage de mutants vont dans `docs/mutation-triage.md`, les faits vérifiés contre l’oracle dans `docs/oracle-notes.md`, les règles de processus dans `CODING_STANDARDS.md` ou `docs/testing-strategy.md` : ce ne sont pas des ADR.

## 8. Commits

- Un commit atomique par unité logique, sans mélanger des changements non liés.
- Un commit porte une seule unité logique : un refactor ne mélange ni nettoyage de style ni remappage de liens extérieurs. Les corrections issues de la revue suivent dans le même commit ou dans un commit `fix:` distinct.
- Un changement de conception ou une décision d’architecture hors du périmètre d’une issue exige un accord explicite de l’utilisateur, et l’ADR correspondante suit la procédure du §7.

### Workflow branches + PR

Tout travail sur une issue se fait sur une **branche dédiée**, jamais directement sur `main` :

1. `git checkout main && git pull`
2. `git checkout -b feat/issue-N-slug` (préfixes : `feat/`, `fix/`, `docs/`, `chore/`)
3. `@implement` implémente et commit sur la branche
4. `git push -u origin feat/issue-N-slug`
5. Créer la PR (`gh pr create --title "..." --body "..."`)
6. `@code-review` relit la PR (axes Standards + Spec)
7. Merge via la PR

La règle de protection de branche sur `main` (créée, active au passage du repo en public) rendra cette étape obligatoire : PR + status checks requis avant merge.

## Agent skills

### Issue tracker

Les issues et specs vivent dans GitHub Issues (`XavierBerger/rrrdb`). Voir `docs/agents/issue-tracker.md`.

### Triage labels

Vocabulaire par défaut des cinq rôles de triage (`needs-triage`, `needs-info`, `ready-for-agent`, `ready-for-human`, `wontfix`). Voir `docs/agents/triage-labels.md`.

### Domain docs

Layout `single-context` (`GLOSSARY.md` et `docs/adr/` à la racine). Voir `docs/agents/domain.md`.
