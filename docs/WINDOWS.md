# obop for Windows

The control plane serves an installable web app at `/app/`. Its manifest starts at
`/app/#sign-in` and covers only `/app/`. The rest of the public website and each
instance's own installation keep their existing identities.

![Sign-in screen with the Self-hosted instances button](windows-sign-in.png)

## Open an instance

- **Hosted by obop.** Sign in to your obop account, choose a running instance and
  select **Open back office**. Linked owners use the existing one-time launch.
  If an instance has no owner link, sign in at its own login page.
- **Self-hosted.** Choose **Self-hosted instances** on the sign-in screen or
  dashboard. Enter the back-office address, such as `https://office.example/admin/`.
  Include the port or a custom admin prefix if your administrator supplied one.
  Choose **Review address**, check the full destination, then follow the link.
  Review checks the address format only. It does not check the server's identity.
  The instance opens in a separate tab and handles authentication itself.
  You do not need an obop hosting account.

**Save in this browser** remembers just the address. It is visible to anyone using
that browser profile, even after signing out. **Forget** removes the shortcut.
Sign out on the instance separately to end its session. There is no sync between
devices. The launcher needs network access to the control plane, and the device
must be able to reach the instance over HTTPS.

## Package for the Microsoft Store

1. Deploy the site and platform build together. Check the manifest at
   [obop.dev/app/manifest.webmanifest](https://obop.dev/app/manifest.webmanifest)
   and both PNG icons. In Edge install the app from [the account page](https://obop.dev/app/)
   and verify a fresh start, a linked owner launch and an independent instance.
2. In the verified company account, reserve the approved app name. Copy the
   package identity name, publisher and publisher display name from **Product identity**.
3. Follow [Microsoft's PWA packaging steps](https://learn.microsoft.com/windows/apps/publish/publish-your-app/pwa/app-package-requirements)
   with [PWABuilder](https://www.pwabuilder.com/) and the HTTPS account page.
   Keep the package identity stable. Test the generated package on Windows before submission.
4. Include accurate screenshots, support and privacy links, the applicable source
   and license information, and a working demo account in private certification
   notes. Use isolated sample data. Keep credentials out of the repository and public listing.
   Verify the hosted and self-hosted flows against the package before requesting publication.
