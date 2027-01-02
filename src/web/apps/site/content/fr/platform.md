---
title: "Plateforme"
description: "Comment fonctionne la plateforme obop : des instances avec une base de données par entreprise, les modules et la place de marché, les groupes de droits, les classes de données et le masquage, les approbations, et les interfaces MCP, REST et CLI."
lead: "Un seul programme, un seul modèle de données, quatre points d’entrée. Cette page explique comment les pièces s’assemblent."
eyebrow: "Comment ça marche"
---

## Une instance par entreprise

Chaque entreprise fonctionne dans sa propre **instance**, avec sa propre base de données, ses propres utilisateurs et sa propre adresse. C’est vous qui exécutez le programme : un `obop serve` est une instance. Le même programme a un second mode, un plan de contrôle (`obop platform serve`), où chacun s’inscrit et crée ses propres instances ; la personne qui crée une instance en est le premier administrateur. SpaceCorps en exploite un pour un essai gratuit (« Essayer gratuitement » en haut de la page) ; l’hébergement payant n’est pas encore proposé. Voir [Instances](/docs/concepts/instances/).

Le stockage est SQLite pour essayer, PostgreSQL pour un usage réel. Pour l’instant, les enregistrements sont stockés sous forme de documents JSON ; la couche de commandes vérifie les types de champs, et un gestionnaire de schéma est prévu.

## Les modules sont des applications

Une application est un **module** : une description de modèles, de champs, de groupes de droits et d’actions de flux de travail. Six applications intégrées ont une page sur ce site (Contacts, Produits, CRM, Ventes, Facturation, Connecteurs). 24 autres sont fournies sous forme de paquets, et 22 d’entre elles ont aussi une page. Vous ajoutez des applications depuis la place de marché en un clic, ou vous téléversez votre propre fichier.

Comme chaque module passe par un seul registre, un contact est le même contact dans les applications CRM, Ventes et Facturation, et chaque module reçoit la même API, les mêmes écrans, les mêmes droits et les mêmes règles de confidentialité. Voir [Applications et modules](/docs/concepts/apps-and-modules/) et la [liste des applications](/apps/).

## Place de marché

La place de marché est un simple hébergement statique qui sert `index.json` et un fichier `obop.toml` par paquet. Le catalogue fourni est livré avec le programme ; vous pouvez aussi indiquer à une instance votre propre hébergement. Chaque fichier téléchargé est contrôlé comme un fichier téléversé. Voir [Place de marché](/marketplace/).

## Droits d’accès

Les modèles, les champs et les actions nomment des groupes de droits tels que `crm.user` ou `invoicing.manager`. Les personnes détiennent des groupes ; les jetons d’agent portent un sous-ensemble des groupes de leur propriétaire. Voir [Groupes de droits](/docs/concepts/permission-groups/).

## Classes de données et masquage

Chaque champ déclare une classe de données (aucune, annuaire public, interne, RH confidentielles, catégorie particulière, financière, secrète) et indique s’il s’agit d’une donnée personnelle. Les personnes voient les valeurs selon leurs droits, sauf les champs de classe secrète, qui ne sont jamais renvoyés. Les agents voient les données personnelles sous forme de jetons de masquage et ne voient pas du tout les classes sensibles ; ils peuvent renvoyer des jetons pour désigner une valeur sans la voir. Voir [Classes de données et masquage](/docs/concepts/data-classes-and-masking/).

## Flux de travail et approbations

Les changements d’état sont des actions nommées. Une action peut exiger un groupe plus restreint et peut requérir une approbation. Un agent ne peut que proposer une action qui requiert une approbation : le serveur renvoie un plan et ne change rien tant qu’une personne ne l’a pas approuvé. De même, les agents ne peuvent que proposer la suppression d’enregistrements. Voir [Flux de travail et approbations](/docs/concepts/workflows-and-approvals/).

## Quatre points d’entrée, un seul jeu de commandes

| Interface       | Pour                      | Comment                                                                                                   |
| --------------- | ------------------------- | --------------------------------------------------------------------------------------------------------- |
| Application web | Les personnes             | Générée à partir des descriptions de modules : listes, tableaux, formulaires.                             |
| REST            | Scripts, services, agents | `POST /api/{model}/{command}` avec un jeton Bearer. [Référence REST](/docs/reference/rest-api/)           |
| MCP             | Agents IA                 | `obop mcp` via stdio ou `/mcp` via HTTP, un outil par commande. [Se connecter via MCP](/docs/agents/mcp/) |
| CLI             | Shell et cron             | `obop call model command key=value`. [Référence de la CLI](/docs/reference/cli/)                          |

Toutes appellent le même répartiteur : les contrôles des droits, le masquage et les approbations sont donc identiques.

## Avant la mise en service

Vérifiez les droits, le stockage et les paramètres de votre installation.

- Un paquet peut vérifier un entier avec WebAssembly ou envoyer certains champs à une application distante par webhook HTTPS signé. L’opérateur doit autoriser chaque commande pour la version concernée. Les composants nécessitent un environnement isolé.
- Dans CRM, Ventes et Facturation, les droits dépendent du propriétaire et du rôle de responsable. Les lignes suivent leur commande ou facture. Les répertoires et les livres comptables sont partagés selon les rôles. Attribuez les anciens enregistrements à la mise à jour.
- L’historique indique qui a modifié quels champs et quand. Vous devez disposer de droits de lecture sur l’enregistrement et sur chaque champ au moment de la consultation. L’historique enregistre et affiche les anciennes et nouvelles valeurs uniquement pour les champs de type choix, oui/non ou entier qui sont stockés, sans données personnelles et de classe `none`. Pour les autres champs, seul le nom apparaît. Les agents ne voient aucune valeur dans l’historique. Les lectures ordinaires en sont exclues. Les événements de compte figurent dans le journal de sécurité.
- Après une nouvelle connexion, le propriétaire disposant de `api.export_owner` peut exporter les enregistrements et les fichiers. Protégez l’archive. Chaque export CSV est limité à 20 000 lignes. Utilisez des sauvegardes chiffrées pour la restauration. Sans `OBOP_SECRET_KEY`, `obop backup --plain` peut inclure la clé générée.
- Le plan de contrôle programme des sauvegardes quotidiennes lorsque l’opérateur définit `OBOP_INSTANCE_BACKUP_DIR`. Utilisez un stockage persistant, conservez les clés à part et testez la restauration.

La [feuille de route](/roadmap/) indique ce qui est réalisé et ce qui ne l’est pas.
