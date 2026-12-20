# Directives de dépôt et d’architecture pour les agents IA

Ce document décrit l’organisation du dépôt et les consignes applicables à toute IA intervenant sur cette crate Rust.

## 1. Structure du dépôt

```text
rrrdb/
├── .github/                     # CI/CD
├── docs/                        # Documentation technique et utilisateur
├── prompt-context/              # Pilotage, roadmap et décisions IA
│   ├── roadmap.md               # Source unique de l’avancement
│   ├── roadmap/                 # Un plan détaillé par étape, par phase
│   ├── README.md                # Index du contexte projet
│   ├── decisions.md             # Décisions d’architecture validées
│   ├── RULES.md                 # Qualité du code et contrôles
│   └── STRATEGIE_TESTS.md       # Couverture et mutation testing
├── reports/                     # Rapports générés, ignorés par Git
├── src/                         # Code Rust
├── tests/                       # Tests unitaires et d’intégration
├── AGENTS.md                    # Présentes directives
├── Cargo.toml
├── Cargo.lock
└── README.md
```

Les guides de référence destinés aux utilisateurs restent dans `docs/`. Les rapports générés restent dans `reports/`.

## 2. Prise de contexte obligatoire

- Avant toute modification, lire `prompt-context/README.md`, `prompt-context/roadmap.md`, le plan détaillé de l’étape active, `prompt-context/RULES.md` et `prompt-context/decisions.md`.
- Avant d’écrire des tests, lire `prompt-context/STRATEGIE_TESTS.md`.
- Lire les documents de `docs/` cités par le plan actif.

## 3. Roadmap et progression

- `prompt-context/roadmap.md` est l’unique source de vérité pour l’étape en cours et les étapes restantes. Ne pas recréer de fichier `current-task.md` ni de copie du plan actif.
- Les étapes se traitent dans l’ordre de la roadmap, une à la fois. Chaque plan détaillé se trouve sous `prompt-context/roadmap/<phase>/` et porte son identifiant au début de son nom (`Pxxx-...`).
- Une entrée reste dans la roadmap jusqu’à sa validation explicite (`VALIDÉ`). Les plans détaillés restent en place comme définition et historique de l’étape; seule leur entrée de suivi est retirée de `roadmap.md`.
- Une recommandation d’audit ne vaut pas ordre de modifier le code : vérifier le constat, présenter les options et demander une décision lorsqu’un point est discutable ou hors périmètre.

## 4. Règles de code et de tests

- Les règles de code et les commandes de validation sont définies dans `prompt-context/RULES.md`.
- Les objectifs de couverture et de mutation sont définis dans `prompt-context/STRATEGIE_TESTS.md`.
- Respecter les couches, interfaces, conventions et pratiques de test déjà présentes dans le dépôt.

## 5. Langue et commandes shell

- Interaction avec l’utilisateur et documents de pilotage (`AGENTS.md`, `prompt-context/`) : français.
- Commentaires de code, messages d’erreur et documentation utilisateur (`README.md`, `docs/`) : anglais.
- Préfixer les commandes shell avec `rtk` lorsque c’est pertinent (ex. `rtk git status`, `rtk ls`, `rtk grep`, `rtk diff`).

## 6. Règle de conduite (PREPARE / DEMARRE / COMMIT / VALIDÉ)

Une étape se déroule en quatre points, toujours dans cet ordre.

1. **`PREPARE`** — Présenter l’objectif, les fichiers prévus et les vérifications prévues. Demander `DEMARRE`. Ne rien modifier avant cette autorisation.
2. **`DEMARRE`** — Réaliser uniquement l’étape annoncée. Lancer ensuite les vérifications applicables (tests, couverture et mutation selon `STRATEGIE_TESTS.md`), puis présenter les fichiers modifiés, les résultats et le diff au format de `STRATEGIE_TESTS.md` §8. Si une vérification échoue, corriger et reprendre ce point : l’étape reste ouverte et la suivante n’est pas abordée. Demander `COMMIT`. Aucun commit avant cet accord.
3. **`COMMIT`** — Effectuer le commit autorisé. Ne plus modifier le code ensuite. Demander `VALIDÉ` et attendre la réponse, pour laisser l’utilisateur vérifier qu’il ne reste rien à faire.
4. **`VALIDÉ`** — Mettre immédiatement à jour `prompt-context/roadmap.md` : retirer l’entrée validée et désigner la prochaine étape active. Ne modifier aucun autre fichier (code, tests, documentation utilisateur, autre document de pilotage). Créer un commit de clôture dédié ne portant que `prompt-context/roadmap.md`, avec le message `docs: close Pxxx in roadmap (Pxxx)`. La réponse `VALIDÉ` vaut accord explicite pour cette mise à jour et ce commit, et pour eux seuls.

Si un mot-clé est utilisé hors de l’ordre ci-dessus, demander confirmation à l’utilisateur avant d’agir (ex. : `DEMARRE` sans `PREPARE` signale probablement une erreur de mot-clé).

Un changement de conception ou une action d’audit jugée inappropriée exige une décision explicite de l’utilisateur; toute décision d’architecture applicable est consignée dans `decisions.md` selon la procédure suivante.

**ADR avant rédaction.** Toute décision consignée dans `prompt-context/decisions.md` suit deux validations distinctes :

1. **Explication** : chaque décision est présentée séparément, en langage clair — problème posé, options comparées, choix retenu, pourquoi, conséquences et risques, alternative écartée. L’utilisateur doit pouvoir se faire un avis avant de décider.
2. **Validation du texte** : le texte complet de l’entrée ADR (contexte, décision, conséquences) est présenté à l’utilisateur avant toute écriture dans `decisions.md`. Aucune entrée n’est créée ou modifiée dans ce fichier avant cette validation explicite du texte.

Un accord sur le principe, ou les mots-clés `DEMARRE` / `COMMIT`, ne valent **pas** validation du texte ADR, sauf phrase explicite les visant. Tant que le texte n’est pas validé, la décision proposée n’existe que dans le rapport d’étape. Après validation du texte, l’écriture dans `decisions.md` intervient dans le périmètre de l’étape, avant le `COMMIT` qui l’inclut. En cas de doute sur la portée d’un accord, l’agent demande confirmation avant d’écrire.

## 7. Convention de commit

Privilégier un commit atomique par unité logique, sans mélanger des étapes non liées. Aucun commit sans accord explicite préalable de l'utilisateur, sauf le commit de clôture autorisé par `VALIDÉ` comme décrit ci-dessus.

## Agent skills

### Issue tracker

Les issues et specs vivent dans GitHub Issues (`XavierBerger/rrrdb`). Voir `docs/agents/issue-tracker.md`.

### Triage labels

Vocabulaire par défaut des cinq rôles de triage (`needs-triage`, `needs-info`, `ready-for-agent`, `ready-for-human`, `wontfix`). Voir `docs/agents/triage-labels.md`.

### Domain docs

Layout `single-context` (`GLOSSARY.md` et `docs/adr/` à la racine). Voir `docs/agents/domain.md`.
