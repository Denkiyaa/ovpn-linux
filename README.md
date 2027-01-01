# OVPN Tray

Linux için, sistem tepsisinde çalışan bir OpenVPN arayüzü. Rust ve [Slint](https://slint.dev) ile yazıldı.

<img src="docs/bagli.png" width="270" alt="Bağlı durum: canlı trafik grafiği, süre, VPN adresi ve toplamlar"> <img src="docs/adimlar.png" width="270" alt="Bağlanma adımları"> <img src="docs/acik-tema.png" width="270" alt="Açık tema">

## Özellikler

- `.ovpn` profillerini ekle, tek tıkla bağlan ya da birinden diğerine geç
- Profili tek tıkla varsayılan metin düzenleyicinde aç
- İstersen uygulama açılınca seçili profile kendiliğinden bağlanır
- Bağlanma adımları OpenVPN'in gerçek durumunu, her adımın süresiyle gösterir
- Canlı hız grafiği, süre, VPN adresi, indirilen ve yüklenen toplam
- Hatalar anlaşılır bir cümleyle söylenir, ham günlük bir sekme ötede ve kopyalanabilir
- Kullanıcı adı ve parola ya da anahtar parolası gerekiyorsa pencerede sorar, diske yazmaz
- Uygulama çökse bile VPN açık kalır; yeniden açılınca bağlantıyı devralır
- Dar ve dikey açılır, bir düğmeyle geniş görünüme geçer ve seçimini hatırlar
- Türkçe ve İngilizce; dil seçeneklerden değiştirilir, seçilmediyse sistem dilini izler
- Açık ve koyu temaya uyar, bellekte yaklaşık 25 MB yer kaplar

<img src="docs/genis.png" width="640" alt="Geniş görünüm: profiller solda, durum sağda">

## Kurulum

OpenVPN 2.7 veya üstü ve Rust gerekir. Arch / CachyOS:

```sh
sudo pacman -S --needed openvpn rust
git clone https://github.com/Denkiyaa/ovpn-linux.git
cd ovpn-linux
./install.sh --autostart
```

`--autostart`, oturum açılınca uygulamayı tepside başlatır; istemiyorsan yazma. Kaldırmak için `./install.sh --uninstall`.

## Yönetici izni

Tünel açmak root yetkisi ister. Uygulama önce parolasız `sudo` dener, izin yoksa her bağlanışta sistemin parola penceresini açar.

Parola sorulmasın istersen `sudo visudo -f /etc/sudoers.d/openvpn` ile şu satırı ekleyebilirsin:

```
kullanici_adin ALL=(root) NOPASSWD: /usr/bin/openvpn
```

Bunun bir bedeli var: OpenVPN profilleri root olarak komut çalıştırabildiği için, bu satır senin hesabında çalışan her programa root yetkisinin kapısını açar.

## Güvenlik

- Profildeki komut çalıştıran (`up`, `down`, `plugin`…) ve dosya yazan (`log`, `status`…) satırlar OpenVPN'e verilmez. Böylece başkasından gelen bir `.ovpn` dosyası uygulama üzerinden root olarak komut çalıştıramaz.
- DNS'i OpenVPN'in kendi `dns-updown` aracı ayarlar; ev dizininde root olarak çalışan bir betik yoktur.
- Profiller anahtar içerdiği için yalnızca sahibinin okuyabileceği izinle (0600) saklanır.

## Nasıl çalışır

Profiller `~/.local/share/openvpn-tray/profiles` içinde durur. Eklenen profilin yanındaki sertifika ve anahtar dosyaları profile gömülür, bu yüzden asıl klasör silinse de çalışır.

Uygulama OpenVPN'i arka planda başlatır ve durumunu [yönetim arayüzünden](https://openvpn.net/community-docs/management-interface.html) okur.

| Dosya | İşi |
| --- | --- |
| `src/profile.rs` | Profilleri okur, içe aktarır, güvenli hale getirir |
| `src/mgmt.rs` | Yönetim protokolünü ayrıştırır |
| `src/link.rs` | Bağlantının durum makinesi |
| `src/session.rs` | OpenVPN sürecini başlatır ve onunla konuşur |
| `src/tray.rs` | Tepsi simgesi ve menüsü |
| `src/editor.rs` | Profili metin düzenleyicisinde açar |
| `src/i18n.rs` | Arayüz dili ve iki dilli metinler |
| `src/app.rs` | Hepsini arayüze bağlar |
| `ui/` | Slint arayüzü |

Testler: `cargo test`

<a href="https://slint.dev"><img src="https://raw.githubusercontent.com/slint-ui/slint/master/logo/MadeWithSlint-logo-whitebg.png" width="120" alt="Made with Slint"></a>
