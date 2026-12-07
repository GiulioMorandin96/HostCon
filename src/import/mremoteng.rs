//! Reads mRemoteNG's `confCons.xml`: containers become folders, RDP and SSH connections become
//! hosts (address, port, notes, favorite, gateway, clipboard, user), other protocols are listed
//! as skipped. Passwords are decrypted only when the file uses mRemoteNG's default password;
//! a file protected by a password of its own is imported without passwords. Inherited user,
//! domain and password («Eredita») are resolved here. Pure: the text comes in, a plan goes out.

use roxmltree::{Document, Node};

use super::crypto::{self, Cipher, DEFAULT_PASSWORD};
use super::{
    ImportError, Login, Plan, PlannedFolder, PlannedHost, Secret, SkipReason, Skipped, Source,
};
use crate::model::{Host, Protocol};
use crate::text;

/// What mRemoteNG encrypts in `Protected` when no password of the user's own is set.
const NOT_PROTECTED: &str = "ThisIsNotProtected";

/// User, domain and password as seen by a node, after inheritance.
#[derive(Clone, Default)]
struct Credentials {
    user: String,
    domain: String,
    password: Option<Secret>,
}

struct Reader {
    /// `None` when the passwords cannot be read.
    cipher: Option<Cipher>,
    plan: Plan,
}

pub fn parse(file: &str, xml: &str) -> Result<Plan, ImportError> {
    let not_ours = |reason: String| ImportError::NotMRemoteNg {
        file: file.to_owned(),
        reason,
    };
    let document = Document::parse(xml).map_err(|e| not_ours(e.to_string()))?;
    let root = document.root_element();
    if root.tag_name().name() != "Connections" {
        return Err(not_ours(format!("<{}>", root.tag_name().name())));
    }

    let cipher = match (
        root.attribute("EncryptionEngine"),
        root.attribute("BlockCipherMode"),
    ) {
        (Some(engine), _) if !engine.eq_ignore_ascii_case("AES") => None,
        (_, Some(mode)) if mode.eq_ignore_ascii_case("GCM") => Some(Cipher::Gcm {
            iterations: root
                .attribute("KdfIterations")
                .and_then(|i| i.parse().ok())
                .unwrap_or(1000),
        }),
        (_, Some(_)) => None,
        // Files older than the AEAD engine.
        (_, None) => Some(Cipher::Cbc),
    };
    let readable = match (cipher, root.attribute("Protected")) {
        (Some(cipher), Some(check)) => {
            crypto::decrypt(cipher, check, DEFAULT_PASSWORD).as_deref() == Some(NOT_PROTECTED)
        }
        (Some(_), None) => true,
        (None, _) => false,
    };
    let mut reader = Reader {
        cipher: cipher.filter(|_| readable),
        plan: Plan::empty(Source::MRemoteNg),
    };
    reader.plan.protected = !readable;

    let full_file = root
        .attribute("FullFileEncryption")
        .is_some_and(|v| v.eq_ignore_ascii_case("true"));
    if full_file {
        let encrypted = root.text().unwrap_or_default();
        let inner = reader
            .cipher
            .and_then(|c| crypto::decrypt(c, encrypted, DEFAULT_PASSWORD))
            .ok_or_else(|| ImportError::Encrypted {
                file: file.to_owned(),
            })?;
        let wrapped = format!("<Connections>{inner}</Connections>");
        let document = Document::parse(&wrapped).map_err(|e| not_ours(e.to_string()))?;
        reader.children(document.root_element(), None, &Credentials::default());
    } else {
        reader.children(root, None, &Credentials::default());
    }
    Ok(reader.plan)
}

fn flag(node: Node, name: &str) -> bool {
    node.attribute(name)
        .is_some_and(|v| v.eq_ignore_ascii_case("true"))
}

fn value(node: Node, name: &str) -> String {
    node.attribute(name).unwrap_or_default().trim().to_owned()
}

impl Reader {
    fn children(&mut self, parent: Node, folder: Option<usize>, inherited: &Credentials) {
        for node in parent.children().filter(|n| n.has_tag_name("Node")) {
            let credentials = self.credentials(node, inherited);
            if node
                .attribute("Type")
                .is_some_and(|t| t.eq_ignore_ascii_case("Container"))
            {
                let name = Some(value(node, "Name"))
                    .filter(|n| !n.is_empty())
                    .unwrap_or_else(|| text::IMPORT_NO_NAME.to_owned());
                self.plan.folders.push(PlannedFolder {
                    name,
                    parent: folder,
                });
                let index = self.plan.folders.len() - 1;
                self.children(node, Some(index), &credentials);
            } else {
                self.connection(node, folder, credentials);
            }
        }
    }

    /// The node's user, domain and password: its own, or its parent's where it inherits them.
    fn credentials(&self, node: Node, inherited: &Credentials) -> Credentials {
        let user = if flag(node, "InheritUsername") {
            inherited.user.clone()
        } else {
            value(node, "Username")
        };
        let domain = if flag(node, "InheritDomain") {
            inherited.domain.clone()
        } else {
            value(node, "Domain")
        };
        let password = if flag(node, "InheritPassword") {
            inherited.password.clone()
        } else {
            let encrypted = value(node, "Password");
            self.cipher
                .filter(|_| !encrypted.is_empty())
                .and_then(|c| crypto::decrypt(c, &encrypted, DEFAULT_PASSWORD))
                .filter(|p| !p.is_empty())
                .map(Secret::new)
        };
        Credentials {
            user,
            domain,
            password,
        }
    }

    fn connection(&mut self, node: Node, folder: Option<usize>, credentials: Credentials) {
        let address = value(node, "Hostname");
        let name = Some(value(node, "Name"))
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| address.clone());
        let kind = value(node, "Protocol");
        let protocol = match kind.to_uppercase().as_str() {
            "RDP" => Protocol::Rdp,
            "SSH1" | "SSH2" => Protocol::Ssh,
            "HTTP" | "HTTPS" => Protocol::Web,
            "TELNET" => Protocol::Telnet,
            "VNC" => Protocol::Vnc,
            _ => {
                self.skip(name, SkipReason::Protocol(kind));
                return;
            }
        };
        if address.is_empty() {
            self.skip(name, SkipReason::NoAddress);
            return;
        }
        let mut host = Host::new(name, address, protocol);
        host.web.http = kind.eq_ignore_ascii_case("HTTP");
        host.port = node
            .attribute("Port")
            .and_then(|p| p.trim().parse::<u16>().ok())
            .filter(|p| *p != 0 && *p != host.default_port());
        host.notes = value(node, "Descr");
        host.favorite = flag(node, "Favorite");

        let Credentials {
            user,
            domain,
            password,
        } = credentials;
        let user = match protocol {
            Protocol::Rdp
                if !domain.is_empty() && !user.is_empty() && !user.contains(['\\', '@']) =>
            {
                format!("{domain}\\{user}")
            }
            _ => user,
        };
        match protocol {
            Protocol::Rdp => {
                let gateway = value(node, "RDGatewayHostname");
                let usage = value(node, "RDGatewayUsageMethod");
                if !gateway.is_empty() && !usage.eq_ignore_ascii_case("Never") {
                    host.rdp.gateway = Some(gateway);
                }
                if node
                    .attribute("RedirectClipboard")
                    .is_some_and(|v| v.eq_ignore_ascii_case("false"))
                {
                    host.rdp.clipboard = false;
                }
            }
            Protocol::Ssh => {
                host.ssh.user = Some(user.clone()).filter(|u| !u.is_empty());
            }
            Protocol::Web | Protocol::Telnet | Protocol::Vnc => {}
        }
        let (login, user_without_password) = match (user.is_empty(), password) {
            // A web page signs in through the browser, Telnet on the remote side: their
            // credentials are not imported.
            _ if !protocol.uses_profile() => (None, false),
            (false, Some(password)) => (Some(Login { user, password }), false),
            // SSH keeps the user on the host; `ssh` asks for the password itself.
            (false, None) => (None, protocol == Protocol::Rdp),
            (true, _) => (None, false),
        };
        self.plan.hosts.push(PlannedHost {
            host,
            folder,
            login,
            user_without_password,
        });
    }

    fn skip(&mut self, name: String, reason: SkipReason) {
        self.plan.skipped.push(Skipped { name, reason });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A password encrypted by mRemoteNG 1.76 with its default password (public sample, no
    /// real account): «thXLHM96BeKL0ER2».
    const PASSWORD: &str =
        "aEWNFV5uGcjUHF0uS17QTdT9kVqtKCPeoC0Nw5dmaPFjNQ2kt/zO5xDqE4HdVmHAowVRdC7emf7lWWA10dQKiw==";

    fn sample(protected: &str) -> String {
        format!(
            r#"<?xml version="1.0" encoding="utf-8"?>
<mrng:Connections xmlns:mrng="http://mremoteng.org" Name="Connections" Export="false"
    EncryptionEngine="AES" BlockCipherMode="GCM" KdfIterations="1000"
    FullFileEncryption="false" Protected="{protected}" ConfVersion="2.6">
  <Node Name="Clienti" Type="Container" Username="admin" Domain="LAB" Password="{PASSWORD}">
    <Node Name="dc01" Type="Connection" Descr="Controller" Hostname="10.0.0.5" Protocol="RDP"
        Port="3389" InheritUsername="true" InheritDomain="true" InheritPassword="true"
        RDGatewayUsageMethod="Always" RDGatewayHostname="gw.lab.test" RedirectClipboard="false" />
    <Node Name="web" Type="Connection" Hostname="web.lab.test" Protocol="SSH2" Port="2222"
        Username="root" Password="" Favorite="true" />
    <Node Name="Vuota" Type="Container" />
  </Node>
  <Node Name="raw" Type="Connection" Hostname="10.0.0.9" Protocol="RAW" Port="5900" />
  <Node Name="senza" Type="Connection" Hostname="" Protocol="RDP" />
  <Node Name="pc" Type="Connection" Hostname="pc.lab.test" Protocol="RDP" Username="mario" Password="non-leggibile" />
</mrng:Connections>"#
        )
    }

    #[test]
    fn web_pages_come_in_without_credentials() {
        let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<mrng:Connections xmlns:mrng="http://mremoteng.org" Name="Connections" Protected="" ConfVersion="2.6">
  <Node Name="nas" Type="Connection" Hostname="nas.lab.test" Protocol="HTTP" Port="5000"
      Username="admin" Password="x" />
  <Node Name="fw" Type="Connection" Hostname="fw.lab.test" Protocol="HTTPS" Port="443" />
</mrng:Connections>"#;
        let plan = parse("confCons.xml", xml).unwrap();
        assert_eq!(plan.count(Protocol::Web), 2);
        let nas = &plan.hosts[0];
        assert!(nas.host.web.http && nas.login.is_none() && !nas.user_without_password);
        assert_eq!(nas.host.web_url(), "http://nas.lab.test:5000/");
        let fw = &plan.hosts[1];
        assert_eq!((fw.host.web.http, fw.host.port), (false, None));
    }

    fn plan(protected: &str) -> Plan {
        parse("confCons.xml", &sample(protected)).unwrap()
    }

    /// `Protected` as mRemoteNG writes it with its default password.
    fn not_protected() -> String {
        use base64::Engine;
        use base64::engine::general_purpose::STANDARD;
        // Same layout mRemoteNG uses: salt, nonce, ciphertext and tag.
        use aes_gcm::aead::consts::U16;
        use aes_gcm::aead::{Aead, KeyInit, Payload};
        use aes_gcm::aes::Aes256;
        use aes_gcm::{AesGcm, Nonce};
        let salt = [1u8; 16];
        let nonce = [2u8; 16];
        let mut key = [0u8; 32];
        pbkdf2::pbkdf2_hmac::<sha1::Sha1>(DEFAULT_PASSWORD.as_bytes(), &salt, 1000, &mut key);
        let cipher = AesGcm::<Aes256, U16>::new_from_slice(&key).unwrap();
        let body = cipher
            .encrypt(
                &Nonce::<U16>::try_from(nonce.as_slice()).unwrap(),
                Payload {
                    msg: NOT_PROTECTED.as_bytes(),
                    aad: &salt,
                },
            )
            .unwrap();
        STANDARD.encode([salt.as_slice(), &nonce, &body].concat())
    }

    #[test]
    fn folders_hosts_and_options_are_read() {
        let plan = plan(&not_protected());
        assert!(!plan.protected);
        let names: Vec<_> = plan
            .folders
            .iter()
            .map(|f| (f.name.as_str(), f.parent))
            .collect();
        assert_eq!(names, [("Clienti", None), ("Vuota", Some(0))]);

        let dc = &plan.hosts[0];
        assert_eq!(dc.folder, Some(0));
        assert_eq!(
            (
                dc.host.name.as_str(),
                dc.host.address.as_str(),
                dc.host.port
            ),
            ("dc01", "10.0.0.5", None)
        );
        assert_eq!(dc.host.notes, "Controller");
        assert_eq!(dc.host.rdp.gateway.as_deref(), Some("gw.lab.test"));
        assert!(!dc.host.rdp.clipboard);

        let web = &plan.hosts[1];
        assert_eq!(web.host.protocol, Protocol::Ssh);
        assert_eq!(web.host.port, Some(2222));
        assert_eq!(web.host.ssh.user.as_deref(), Some("root"));
        assert!(web.host.favorite && web.login.is_none() && !web.user_without_password);
    }

    #[test]
    fn inherited_credentials_with_the_domain_become_a_login() {
        let plan = plan(&not_protected());
        let login = plan.hosts[0].login.as_ref().unwrap();
        assert_eq!(login.user, "LAB\\admin");
        assert_eq!(login.password, Secret::new("thXLHM96BeKL0ER2".into()));
        // A password that cannot be decrypted leaves the user without a profile.
        let pc = plan.hosts.iter().find(|h| h.host.name == "pc").unwrap();
        assert!(pc.login.is_none() && pc.user_without_password);
        assert_eq!(plan.users_without_password(), 1);
    }

    #[test]
    fn other_protocols_and_hosts_without_address_are_skipped() {
        let plan = plan(&not_protected());
        assert_eq!(
            plan.skipped,
            [
                Skipped {
                    name: "raw".into(),
                    reason: SkipReason::Protocol("RAW".into())
                },
                Skipped {
                    name: "senza".into(),
                    reason: SkipReason::NoAddress
                },
            ]
        );
        assert_eq!(
            (plan.count(Protocol::Rdp), plan.count(Protocol::Ssh)),
            (2, 1)
        );
    }

    #[test]
    fn a_file_with_a_password_of_its_own_is_imported_without_passwords() {
        // `Protected` encrypted with another password does not read as «not protected».
        let plan = plan(PASSWORD);
        assert!(plan.protected);
        assert!(plan.hosts.iter().all(|h| h.login.is_none()));
        assert_eq!(plan.hosts.len(), 3);
    }

    #[test]
    fn other_files_are_refused() {
        assert!(matches!(
            parse("a.xml", "<root/>"),
            Err(ImportError::NotMRemoteNg { .. })
        ));
        assert!(matches!(
            parse("a.xml", "non è xml"),
            Err(ImportError::NotMRemoteNg { .. })
        ));
    }
}
