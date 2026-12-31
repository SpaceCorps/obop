---
title: "Utiliser l'assistant IA"
description: "Comment utiliser l'assistant IA du back-office d'obop et comment le mettre en place : demander, approuver ce qu'il propose, choisir son niveau, connecter un modèle avec votre propre clé, et ce que veulent dire ses messages."
lead: "Pour toutes les personnes qui travaillent avec l'assistant, et pour celle qui le met en place."
---

Ce que l'assistant sait faire, ce qu'il ne peut pas atteindre et ce qui quitte votre instance se trouve sur la page [L'assistant IA](/assistant/). Cette page-ci est le mode d'emploi.

## Lui demander quelque chose

1. Choisissez _Assistant IA_ dans la barre du haut, ou appuyez sur Ctrl+J (Cmd+J sur un Mac). Un panneau s'ouvre à côté de la page où vous êtes. Sur un téléphone très étroit, le bouton est dans le menu du compte.
2. Écrivez une question ou une consigne et appuyez sur Entrée. Maj+Entrée commence une nouvelle ligne.
3. Lisez la réponse. La ligne _1 outil utilisé_ s'ouvre et montre quelle commande a été exécutée, ce qu'elle a reçu et ce qu'elle a renvoyé.

Tant que l'assistant travaille, le bouton d'envoi affiche _Arrêter_. Utilisez-le pour arrêter la réponse : l'assistant ne commence plus rien. Ce qu'il a déjà modifié reste modifié, et la conversation dit que vous l'avez arrêté et ce qui avait été fait jusque-là.

Dans ce qu'il lit de vos enregistrements, l'assistant ne voit les noms, les adresses e-mail et les autres champs marqués comme données personnelles que sous la forme de jetons de substitution. Il ne peut donc pas chercher un contact par son nom : donnez-lui un autre repère, par exemple le titre d'une piste ou le numéro d'une commande. Dans la réponse, vous voyez de nouveau les vrais noms. Ce que vous écrivez, et le texte libre comme les titres et les descriptions, il le voit tel quel : voir [Ce qui quitte votre instance](/assistant/#ce-qui-quitte-votre-instance-et-ou-cela-va).

_Ouvrir en pleine page_ montre la même conversation sur une page à part, avec vos conversations précédentes à côté.

## Décider de ce qu'il propose

Au niveau _Assistant_, chaque modification devient une demande.

1. Dans la conversation, une carte indique _En attente de votre approbation_. Choisissez _Vérifier_.
2. La demande montre ce qui changerait. _Approuver et créer_ (ou _Approuver et enregistrer_, _Approuver et supprimer_) l'exécute. _Rejeter_ l'abandonne, avec un motif si vous voulez en donner un ; l'assistant peut lire ce motif.

Les mêmes demandes se trouvent sur la page _Approbations_, derrière le bouton avec la coche dans la barre du haut. Le nombre affiché est celui des demandes qui vous attendent. Voir [La boucle d'approbation](/docs/agents/approvals/).

## Vos conversations

Ouvrez _Conversations_ en haut du panneau pour rechercher, renommer ou archiver une conversation. Pour la supprimer, sélectionnez la corbeille à côté de son nom et confirmez.

- Dans obop, vous seul pouvez ouvrir vos conversations.
- _Supprimer_ retire définitivement une conversation et ses messages de la base de données. Une sauvegarde faite auparavant les contient encore.
- obop ne supprime pas les conversations de lui-même. Il n'a pas encore de durée de conservation pour elles.

## Choisir ce qu'il peut faire seul

Il vous faut les droits d'un administrateur (`platform.admin`). Ouvrez _Personnaliser, Agents d'IA_, déplacez le curseur et choisissez _Enregistrer_. Le bouton à côté du champ de message ouvre le même curseur ; là, un choix ne compte qu'avec _Définir pour tout le monde_. Le niveau _Complète_ demande d'abord une confirmation aux deux endroits.

Il y a un seul niveau pour toute l'instance : il vaut donc pour tout le monde. Un changement fait avec le curseur est inscrit au journal de sécurité.

## Connecter un modèle

L'assistant a besoin de l'adresse et de la clé d'un service qui comprend l'API Messages d'Anthropic. Indiquez les deux sur le serveur et redémarrez obop ; [L'utiliser avec votre propre clé](/assistant/#l-utiliser-avec-votre-propre-cle) montre comment avec Docker :

```bash
OBOP_AI_BASE_URL=https://api.anthropic.com
OBOP_AI_KEY=your-key
```

| Variable               | Ce qu'elle fait                                                                                                                                                                                                                                                                            | Quand elle n'est pas définie                              |
| ---------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ | --------------------------------------------------------- |
| `OBOP_AI_BASE_URL`     | L'adresse du fournisseur de modèle, ou d'un proxy à vous. Elle doit commencer par `https`, avoir un certificat valide et mener à une adresse IP publique : une adresse d'un réseau privé ou de la même machine est refusée. obop envoie ses questions à `/v1/messages` sous cette adresse. | L'assistant affiche _L'IA n'est pas configurée_.          |
| `OBOP_AI_KEY`          | La clé pour cette adresse. obop ne l'affiche jamais et ne l'écrit dans aucun journal.                                                                                                                                                                                                      | L'assistant affiche _L'IA n'est pas configurée_.          |
| `OBOP_AI_EU`           | `1` indique que le service du modèle, et tout ce qui se trouve derrière lui, garde les données dans l'UE. obop ne peut pas le vérifier : c'est votre propre déclaration. Cela ne compte que si _UE uniquement_ est activé dans l'application _Connecteurs_.                                | Avec _UE uniquement_, l'assistant n'envoie rien.          |
| `OBOP_AI_MODEL`        | Le nom du modèle.                                                                                                                                                                                                                                                                          | Le premier de `OBOP_AI_MODELS`, sinon `claude-sonnet-5-6` |
| `OBOP_AI_MODELS`       | Une liste de noms de modèles séparés par des virgules, 16 au plus. Un administrateur peut alors choisir l'un d'eux sous _Personnaliser, Agents d'IA_.                                                                                                                                      | Seulement ce modèle                                       |
| `OBOP_AI_AUTONOMY`     | Le niveau tant qu'aucun administrateur n'en a choisi un : `0` Lecture seule, `1` Lecture et propositions, `2` Assistant, `3` Complète.                                                                                                                                                     | `2`                                                       |
| `OBOP_AI`              | `off` retire l'assistant de l'instance. Aucun écran ne peut le remettre en marche.                                                                                                                                                                                                         | L'assistant est là.                                       |
| `OBOP_AI_TURNS`        | Sur combien de réponses toute l'instance travaille en même temps, de 1 à 64. Une question sans place libre en attend une pendant 30 secondes au maximum.                                                                                                                                   | `32`                                                      |
| `OBOP_AI_PROMPT_CACHE` | `off` retire les marques qui permettent au fournisseur de garder quelques minutes la partie répétée d'une demande et de la relire à moindre coût. Pour une adresse qui refuse ces marques.                                                                                                 | Activé                                                    |

- **Fixez une limite de dépenses chez le fournisseur.** obop limite la taille d'une réponse (voir plus bas), mais pas l'argent que vous dépensez.
- **Autorisez l'adresse.** Si un administrateur tient une liste d'hôtes autorisés dans l'application _Connecteurs_, l'hôte de l'adresse doit y figurer. Si les flux de données y sont coupés, l'assistant l'est aussi.

## Le désactiver

Un administrateur le désactive pour tout le monde sous _Personnaliser, Agents d'IA_ avec _Activer l'assistant IA_. Le bouton de la barre du haut disparaît alors. Sur le serveur, `OBOP_AI=off` a le même effet.

## Limites

- Une réponse peut prendre 120 secondes, 8 questions au modèle et 80 000 tokens. Elle peut modifier 25 enregistrements immédiatement.
- Une personne peut envoyer 20 messages par minute, et 3 conversations peuvent recevoir une réponse en même temps.
- Avec une question, l'assistant reçoit les messages précédents de la conversation : 30 au maximum et 24 000 caractères au maximum. Dans une conversation qui devient plus longue, la moitié la plus ancienne est laissée de côté.
- Une demande que personne ne traite prend fin après 7 jours.

## Ce que veulent dire les messages

Les messages sont dans la langue du back-office.

| Message                                                                                                   | Ce qu'il veut dire                                                                                                                                                                                                          |
| --------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| L'IA n'est pas configurée                                                                                 | L'adresse ou la clé manque, ou il manque `https://` devant l'adresse. Voir [Connecter un modèle](#connecter-un-modele).                                                                                                     |
| La clé d'IA a été refusée. Un administrateur doit la vérifier.                                            | Le fournisseur n'accepte pas `OBOP_AI_KEY`.                                                                                                                                                                                 |
| Le service d'IA ne connaît pas le modèle ...                                                              | `OBOP_AI_MODEL` désigne un modèle que le fournisseur n'a pas.                                                                                                                                                               |
| Le service d'IA est indisponible. Réessayez plus tard.                                                    | Le fournisseur est surchargé ou injoignable, ou bien le compte chez lui a atteint une limite ou n'a plus de crédit. Ou bien obop refuse l'adresse, parce qu'elle commence par `http://` ou mène à un réseau privé.          |
| Je me suis arrêté avant la fin : ...                                                                      | La réponse a atteint l'une des limites ci-dessus. Le message dit ce qui a été modifié jusque-là. Demandez moins de choses à la fois.                                                                                        |
| Les flux de données sont désactivés sur cette instance.                                                   | Un administrateur a coupé tous les flux de données dans _Connecteurs_.                                                                                                                                                      |
| L'adresse du service d'IA ne figure pas dans la liste des hôtes autorisés de cette instance.              | Ajoutez l'hôte de `OBOP_AI_BASE_URL` à la liste dans _Connecteurs_.                                                                                                                                                         |
| Beaucoup de personnes utilisent l'assistant en ce moment, et il n'a pas pu prendre votre message à temps. | Pendant tout le temps où votre message pouvait attendre, l'instance travaillait déjà sur autant de réponses qu'elle en prend à la fois (`OBOP_AI_TURNS`). Rien n'a été enregistré ni modifié : renvoyez-le dans un instant. |
