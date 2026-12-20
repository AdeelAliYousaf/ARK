# Private Asterisk and Linphone lab

These templates set up the SIP side for real device tests with ARK's ARI controller and RTP bridge. Use a dedicated lab host or merge the relevant blocks into an existing configuration with unique names. The examples assume one authorized SIP recipient.

## Prepare the host

Use a Linux system that can run Asterisk and reach both mobile clients through Tailscale. An existing private Linux host is suitable. To use this Windows laptop, install WSL2 using Microsoft's instructions in an elevated terminal and restart if prompted. Before committing to WSL2, confirm bidirectional UDP from the phone to the Linux instance and back. Windows-to-WSL loopback forwarding for HTTP does not establish mobile RTP reachability. Check the Windows and Hyper-V firewalls if using mirrored networking or forwarding. [WSL installation](https://learn.microsoft.com/en-us/windows/wsl/install) · [WSL networking](https://learn.microsoft.com/en-us/windows/wsl/networking) · [Tailscale with WSL2](https://tailscale.com/docs/install/windows/wsl2)

Install Asterisk and the required PJSIP, ARI, HTTP, and RTP modules through the Linux distribution's supported packages. Ensure the host has a tailnet address before starting Asterisk. A private Linux host with a dedicated Tailscale node is preferable when the WSL topology cannot provide direct SIP and RTP reachability.

Copy the appropriate examples from `infrastructure/asterisk/` into the Asterisk configuration after backing up existing files. Replace `TAILNET_IPV4` with the documented interface address and replace both password placeholders with separately generated strong secrets. Set the file ownership and permissions so only root and the Asterisk service can read the credentials. Start and enable Asterisk using the distribution's service manager. Use `systemctl status asterisk` and `journalctl -u asterisk` to diagnose startup or transport failures. A bind address change requires a service restart.

Keep ARI on loopback. For testing from a different device, establish an authenticated tunnel or run the diagnostic on the host. Keep Ollama on Windows loopback. In the tailnet policy, allow only the approved mobile device identities to reach SIP UDP 5060 and RTP UDP 10000–10019 on the lab host. Leave public port forwarding disabled. This profile uses PCMU and PCMA over the private Tailscale transport. [Asterisk PJSIP endpoint examples](https://docs.asterisk.org/Configuration/Channel-Drivers/SIP/Configuring-res_pjsip/res_pjsip-Configuration-Examples/) · [Asterisk REST interface](https://docs.asterisk.org/Configuration/Interfaces/Asterisk-REST-Interface-ARI/Getting-Started-with-ARI/)

## Register the owner and place a foreground test call

ARK's **Call Me** conversation uses the same local Whisper Small Q5_1 model as desktop dictation. The SIP and RTP echo tests run independently of speech recognition. [Model placement](speech.md#local-speech-recognition)

1. Join the iPhone or Android tablet to the same authorized tailnet and connect Tailscale.
2. Add a SIP account in Linphone. Use `ark-owner` as account and authentication username, the Asterisk tailnet IPv4 as server or domain, UDP port 5060, and the provisioned SIP secret. Enable PCMU or PCMA.
3. Open Linphone in the foreground. On the Asterisk host, run `sudo asterisk -rx 'pjsip show contacts'` and confirm the owner endpoint has one current contact.
4. From the Asterisk host, run `sudo asterisk -rx 'channel originate PJSIP/ark-owner application Playback demo-congrats'`. Use an installed Asterisk sound file if the demo prompt is absent. Answer on the approved device and check both ringing and playback. This verifies basic SIP signaling and one-way RTP only.
5. If the endpoint does not ring, check registration, the advertised SIP contact address, Tailscale grants and UDP transport. If it rings but there is no audio, check negotiated codecs and the RTP addresses/ports advertised in SDP. Stop the service with `sudo systemctl stop asterisk` when the lab is idle. Disable service startup separately if the host should remain inactive after a reboot.

To accept ARK telephony, validate ARI in the Calling Center, then run the SIP and RTP echo tests before testing bidirectional speech with **Call Me**. Check RTP sequence, timestamps, sample format, transcoding, and jitter during the media tests. The RTP port used for ARK media is separate from the phone's negotiated RTP session. [External Media](https://docs.asterisk.org/Development/Reference-Information/Asterisk-Framework-and-API-Examples/External-Media-and-ARI/)

## Locked-screen acceptance

Test foreground, background, and locked-screen calls separately on each physical device. Repeat after the registration has aged and after a network change. On iOS, a dormant SIP client may need APNs VoIP push even with Tailscale connected. Android background behavior also depends on client settings and FCM. For stock Linphone, a self-hosted proxy needs an authorized push-delivery arrangement compatible with the installed application's credentials. Flexisip can negotiate and send pushes with suitable infrastructure. A managed SIP provider can introduce hosting, credentials and fees. Verify the specific service and measure call delivery on the intended mobile devices before making reliability claims. [Linphone push requirements](https://wiki.linphone.org/xwiki/wiki/public/view/Linphone/Sending%20push%20notification%20to%20Linphone%20mobile%20Apps/) · [Flexisip push configuration](https://wiki.linphone.org/xwiki/wiki/public/view/Flexisip/Core%20servers/Configuration/Push%20notifications/)
