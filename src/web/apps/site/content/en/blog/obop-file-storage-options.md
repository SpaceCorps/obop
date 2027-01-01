---
title: "File storage in obop: database, folder, S3 bucket or Google Drive"
description: "Where obop keeps uploaded files: the database, a directory, an S3 bucket, Google Drive or SharePoint, what is tested, and how to move files safely."
date: "2026-12-26"
author: "obop"
---

File storage in obop is a choice you make once and can change later: uploaded pictures and documents can stay with the database, go to a folder on disk, an S3 bucket, Google Drive or a Microsoft 365 site. This post explains each option, how to set it, what has been tried and what can go wrong. The records about your files always stay in the database. Only the bytes move.

## Where do files go by default?

Uploads are stored as blobs named by the [SHA-256](https://en.wikipedia.org/wiki/SHA-2) of their content, so the name follows the content. With no setting, the place depends on the database. SQLite keeps them in a directory beside the database file, named after it with `.blobs`. [PostgreSQL](https://www.postgresql.org/) keeps them inside the database. The in-memory mode keeps them in memory, which is only for tests.

The [deployment guide](https://github.com/SpaceCorps/obop/blob/main/docs/DEPLOY.md) lists the settings. [The self-hosting post](/blog/self-hosting-obop-docker-postgresql/) and the [self-hosting reference](/docs/reference/self-hosting/) cover the rest of a deployment.

## Which settings choose the place?

There are two server variables, and you set at most one:

| Setting                        | Files go to                                  |
| ------------------------------ | -------------------------------------------- |
| neither                        | beside SQLite, or inside PostgreSQL          |
| `OBOP_BLOB_DIR`                | that directory, for example a mounted volume |
| `OBOP_BLOB_STORE=s3://...`     | an S3 bucket, one sealed object per file     |
| `OBOP_BLOB_STORE=gdrive://...` | a Google Drive folder, one file per blob     |

Setting both is refused at start, because neither could be said to win. See the [environment reference](/docs/reference/environment/) for the other variables.

Changing a variable does not move files. The records still name files in the old place, and those files answer as missing. To move an instance this way, take a backup with the old setting and restore it into a new, empty database with the new one. [Backups and restore](/blog/backups-restore-and-migrations/) explains that process.

## Can you choose the place without restarting?

Yes. An administrator opens Connectors, then File storage, and picks obop's own storage, a connected Google Drive, an S3 bucket or a SharePoint or OneDrive for Business site. Choosing a place first writes a small test file, reads it back and deletes it. After that, new uploads from every app go there. The repository marks this choice as built, with the decision still proposed.

<figure>
<img src="/blog/obop-file-storage-options/file-storage-page.png" alt="Real screenshot of the File storage page on a local build: obop's own storage in use and ready, Google Drive not connected, and buttons to connect Microsoft 365 or an S3 bucket." width="1920" height="1140" style="max-width:100%;height:auto">
<figcaption>Screenshot of a fresh local instance using obop's own storage.</figcaption>
</figure>

Older files stay where they were and still open. Move older files here copies each one, reads it back, compares it and only then deletes the old copy. An agent can list and check places, but using a new place or moving files needs a person's approval, as in the [approval loop](/docs/agents/approvals/). Both are written to the security log.

## How does an S3 bucket work?

[S3](https://docs.aws.amazon.com/AmazonS3/latest/userguide/Welcome.html) is Amazon's object storage, and many providers offer the same interface. If object storage is new, the video [What is Object Storage?](https://www.youtube.com/watch?v=ZfTOQJlLsAs), by IBM Technology on YouTube, explains it. It is not about obop.

Every file is encrypted inside the server before it leaves, with [ChaCha20-Poly1305](https://www.rfc-editor.org/rfc/rfc8439) under a key of its own. Requests go over HTTPS only and are signed with [Signature Version 4](https://docs.aws.amazon.com/AmazonS3/latest/API/sig-v4-authenticating-requests.html). A file that was changed or swapped in the bucket is refused. No public or signed link to the bucket is ever made.

<figure>
<img src="/blog/obop-file-storage-options/connect-s3.png" alt="Real screenshot of the connect dialog for an S3 bucket on a local build: name, endpoint, bucket, folder and region fields, followed by legal basis and test steps." width="1920" height="1140" style="max-width:100%;height:auto">
<figcaption>Screenshot of the settings step when connecting a bucket, with nothing entered.</figcaption>
</figure>

With the variable form you also set the endpoint, the access key and `OBOP_BLOB_KEY`, the key that seals the files:

```bash
openssl rand -hex 32
```

Keep a copy of that key outside the server. Without it nobody can read the files in the bucket, and only a backup brings them back. Turn versioning and object locking off, or deleted files stay. Use one bucket or prefix per instance, because the clean-up of unused uploads removes files its own database does not know. The bucket still shows file counts, sizes, times and names to whoever can list it. A connection made on the page uses a key that obop creates and seals itself.

The repository says the bucket store has been tested against a scripted server, a SeaweedFS server in CI and a Sliplane bucket by hand.

## What about Google Drive and Microsoft 365?

The page can keep files in the workspace drive of a connected Google account, in a folder named obop files. Files keep their names, so a team can open them in Drive. Set up your own Google client with the [Drive guide](https://github.com/SpaceCorps/obop/blob/main/docs/GOOGLE-DRIVE-SETUP.md). Publish the consent screen, because a project left in testing ends the sign-in after seven days.

This matters: everybody who can open that drive or site can read every file in it, whatever obop would let them see. Obop's permissions do not reach into Google or Microsoft. Choose a drive whose members are the right people.

<figure>
<img src="/blog/obop-file-storage-options/google-drive.png" alt="Real screenshot of the Google Drive connector page on a local build with no account connected, showing the setup steps for your own Google client." width="1920" height="1140" style="max-width:100%;height:auto">
<figcaption>Screenshot of the Google Drive page before a client is registered.</figcaption>
</figure>

For Microsoft 365, you register an application in Microsoft Entra, and the narrow [Sites.Selected](https://learn.microsoft.com/en-us/graph/permissions-reference#sitesselected) permission on one site is preferred. The client secret expires after at most two years.

Be clear about maturity. The page's Drive path ran against real Google once, with a shared drive and a few small PDF files. The Microsoft path has not been run against the real service. The `gdrive://` variable form has not been run against real Google either, so try it with a test folder.

## Who can read a file in obop?

A signed-in person can open a file only if they may read a record that holds it: the model's read group, the field's group and any row rules. A file you may not see answers like a missing one, even if you know its name. Agents never get the bytes. [Permission groups](/docs/concepts/permission-groups/) explains groups, and [Sign and Documents](/blog/sign-and-documents-pdf-signing/) shows an app that relies on files.

## What limits should you plan for?

- One person may upload 40 files in ten minutes by default. An operator can raise it with `OBOP_BLOB_UPLOADS_PER_10_MINUTES` for a bulk load.
- A file field allows 25 MiB unless it declares another cap, and at most 64 MiB.
- Files go up and down whole, in memory.
- Small picture previews always stay in obop's own storage.
- Backups carry the files from every place, so a backup needs the network and your server key.
- A copy of a database keeps the same connections. Deleting a record in the copy deletes the real file, so switch the copy to obop's own storage first.

Run `obop storage check` after any change. It stores, reads and deletes a test file. For the server key behind it, see [security](/docs/reference/security/).

## Which one should you pick?

For a small self-hosted instance, the database or a mounted directory is the simplest, and one backup covers everything. Choose a bucket when files grow large or the host's disk is small. Choose Drive or SharePoint only when your team must see the files there and the access rules of that drive fit. You can start simple and move later with Move older files here.

## What to read next

- [Backups, restore drills and migration gates](/blog/backups-restore-and-migrations/).
- [Connectors and GDPR data flows](/blog/connectors-webhooks-and-gdpr-data-flows/), for the legal basis records.
- [The source repository](https://github.com/SpaceCorps/obop), where the storage crates live.
