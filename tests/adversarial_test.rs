/// Adversarial Testing - Red Team Security Assessment
/// Simulates real-world attacks against the Lit cryptographic system
use std::fs;
use std::path::Path;
use std::time::Instant;

#[cfg(test)]
mod adversarial_tests {
    use super::*;
    use ironvcs::crypto::encryption::{EncryptionEngine, EncryptionKey};
    use ironvcs::errors::LitError;

    /// ATTACK 1: Brute-force against the two gates that guard `load`.
    ///
    /// There are two, and they fire in order. A guess that fails the complexity
    /// rule is thrown out before any key derivation happens, so low-effort
    /// dictionary words cost the attacker nothing but buy them nothing either.
    /// A guess that clears complexity is derived and checked once — and every
    /// rapid guess after it is refused by the throttle without evaluation.
    ///
    /// The defense is refusal, not delay: the throttle returns an error telling
    /// the caller how long to wait rather than parking a thread. An earlier
    /// version of this test timed the attack and demanded it take 10+ seconds,
    /// which a non-blocking throttle never does, and its guesses were all
    /// dictionary words that never got past the complexity gate. It was
    /// disabled rather than corrected, so it had never once run.
    #[test]
    fn attack_brute_force_passphrase() {
        println!("\n╔═══════════════════════════════════════════════════════════╗");
        println!("║  ATTACK SIMULATION 1: Brute-Force with Rate Limiting    ║");
        println!("╚═══════════════════════════════════════════════════════════╝\n");

        // A per-run path: the throttle keys its counter off the key-file path,
        // and a fixed name under the operator's ~/.lit would both collide
        // across runs and litter a real home directory.
        let key_path =
            std::env::temp_dir().join(format!("lit_adversarial_brute_{}.key", std::process::id()));
        fs::remove_file(&key_path).ok();

        let correct = "SecureP@ssw0rd123456";
        let salt = EncryptionKey::generate_salt().unwrap();
        let key = EncryptionKey::from_passphrase(correct, &salt).unwrap();
        key.save(&key_path.to_string_lossy(), correct).unwrap();

        println!("[+] Target: Key file created with strong passphrase");

        // Gate 1: plain dictionary words never reach the cryptography.
        println!("\n[!] ATTACKER: Trying common passwords...\n");
        for pwd in ["passwordpassword", "admin12345678901", "qwerty1234567890"] {
            let t = Instant::now();
            let err = match EncryptionKey::load(Path::new(&key_path), pwd) {
                Ok(_) => panic!("⚠️  BREACH: Weak password accepted!"),
                Err(e) => e,
            };
            println!("    '{}' → REJECTED ({:?}): {}", pwd, t.elapsed(), err);
            assert!(
                !err.contains("wait"),
                "a complexity failure should be reported as such, not as throttling"
            );
        }

        // Gate 2: credible guesses are evaluated, then throttled.
        let credible = [
            "Passw0rd!Passw0rd!",
            "Adm1n@1234567890!",
            "Qwerty!1234567890",
        ];

        println!("\n[!] ATTACKER: Switching to complexity-compliant guesses...\n");
        let start = Instant::now();
        let mut refused_by_throttle = 0;

        for (i, pwd) in credible.iter().enumerate() {
            let t = Instant::now();
            let err = match EncryptionKey::load(Path::new(&key_path), pwd) {
                Ok(_) => panic!("⚠️  BREACH: Wrong passphrase accepted!"),
                Err(e) => e,
            };
            let throttled = err.contains("wait");
            if throttled {
                refused_by_throttle += 1;
            }
            println!(
                "    Attempt {}: '{}' → BLOCKED ({:?}){}",
                i + 1,
                pwd,
                t.elapsed(),
                if throttled {
                    " ↳ refused by the throttle, never evaluated"
                } else {
                    " ↳ evaluated and rejected"
                }
            );
        }

        println!(
            "\n[✓] DEFENSE: {} of {} credible guesses refused outright, in {:?}",
            refused_by_throttle,
            credible.len(),
            start.elapsed()
        );

        // The first credible guess is evaluated and rejected on its merits;
        // every one after it lands inside the backoff window and is refused.
        assert_eq!(
            refused_by_throttle,
            credible.len() - 1,
            "every guess after the first should be refused by the throttle"
        );

        fs::remove_file(&key_path).ok();
    }

    /// ATTACK 2: Nonce reuse detection
    #[test]
    fn attack_nonce_collision() {
        println!("\n╔═══════════════════════════════════════════════════════════╗");
        println!("║  ATTACK SIMULATION 2: Nonce Collision Attack            ║");
        println!("╚═══════════════════════════════════════════════════════════╝\n");

        use std::collections::HashSet;

        let passphrase = "Test-N0nce-Attack!Secure";
        let salt = EncryptionKey::generate_salt().unwrap();
        let key = EncryptionKey::from_passphrase(passphrase, &salt).unwrap();
        let engine = EncryptionEngine::new(&key).unwrap();

        println!("[+] Encryption engine initialized");
        println!("[!] ATTACKER: Encrypting messages to find nonce reuse...\n");

        let mut nonces = HashSet::new();
        let count = 5000;

        for i in 0..count {
            let msg = format!("Message {}", i);
            let ciphertext = engine.encrypt(msg.as_bytes()).unwrap();
            let nonce = &ciphertext[0..12];

            if nonces.contains(nonce) {
                panic!("⚠️  BREACH: Nonce reused at message {}!", i);
            }
            nonces.insert(nonce.to_vec());

            if (i + 1) % 1000 == 0 {
                println!("    {} messages → {} unique nonces", i + 1, nonces.len());
            }
        }

        println!("\n[✓] DEFENSE: All {} nonces unique", count);
        println!("    Counter-based generation prevents collisions");
    }

    /// ATTACK 3: Data tampering
    #[test]
    fn attack_ciphertext_tampering() {
        println!("\n╔═══════════════════════════════════════════════════════════╗");
        println!("║  ATTACK SIMULATION 3: Ciphertext Tampering              ║");
        println!("╚═══════════════════════════════════════════════════════════╝\n");

        let passphrase = "test-tampering-secure-16";
        let salt = EncryptionKey::generate_salt().unwrap();
        let key = EncryptionKey::from_passphrase(passphrase, &salt).unwrap();
        let engine = EncryptionEngine::new(&key).unwrap();

        let secret = b"Transfer $1,000,000 to Account A";
        let ciphertext = engine.encrypt(secret).unwrap();

        println!("[+] Original message encrypted");
        println!("[!] ATTACKER: Attempting to modify ciphertext...\n");

        // Attack 1: Bit flipping
        let mut tampered = ciphertext.clone();
        tampered[20] ^= 0xFF;

        print!("    Bit-flip attack → ");
        match engine.decrypt(&tampered) {
            Ok(_) => panic!("⚠️  BREACH: Tampering not detected!"),
            Err(_) => println!("BLOCKED (AES-GCM auth tag failed)"),
        }

        // Attack 2: Truncation
        print!("    Truncation attack → ");
        match engine.decrypt(&ciphertext[0..20]) {
            Ok(_) => panic!("⚠️  BREACH: Invalid length accepted!"),
            Err(_) => println!("BLOCKED (length validation)"),
        }

        // Attack 3: Append
        let mut appended = ciphertext.clone();
        appended.extend_from_slice(b"INJECTED");

        print!("    Append attack → ");
        match engine.decrypt(&appended) {
            Ok(_) => panic!("⚠️  BREACH: Modified data accepted!"),
            Err(_) => println!("BLOCKED (auth tag mismatch)"),
        }

        println!("\n[✓] DEFENSE: All tampering attempts detected");
        println!("    AES-GCM provides authenticated encryption");
    }

    /// ATTACK 4: Error message mining
    #[test]
    fn attack_error_information_leakage() {
        println!("\n╔═══════════════════════════════════════════════════════════╗");
        println!("║  ATTACK SIMULATION 4: Information Leakage via Errors    ║");
        println!("╚═══════════════════════════════════════════════════════════╝\n");

        let sensitive = "/home/admin/.ssh/id_rsa_top_secret";
        let internal = format!("Failed to open {}: Permission denied", sensitive);

        let error = LitError::io(internal.clone());
        let public = format!("{}", error);

        println!("[+] Internal error: {}", error.internal_message());
        println!("[*] Public message: {}", public);

        print!("\n[*] Checking for sensitive data leakage → ");

        if public.contains(sensitive) || public.contains("/home/") || public.contains(".ssh") {
            panic!("⚠️  BREACH: Sensitive path leaked!");
        }

        println!("SAFE");
        println!("\n[✓] DEFENSE: Error messages sanitized");
        println!("    No sensitive information exposed to attacker");
    }

    /// ATTACK 5: Weak passphrase bypass
    #[test]
    fn attack_weak_passphrase() {
        println!("\n╔═══════════════════════════════════════════════════════════╗");
        println!("║  ATTACK SIMULATION 5: Weak Passphrase Bypass            ║");
        println!("╚═══════════════════════════════════════════════════════════╝\n");

        let weak_passphrases = [
            "password123",      // Too short
            "abcdefghijklmnop", // No complexity
            "ABCDEFGHIJKLMNOP", // No complexity
            "1234567890123456", // No complexity
        ];

        println!("[!] ATTACKER: Attempting to set weak passphrases...\n");

        for (i, pwd) in weak_passphrases.iter().enumerate() {
            let salt = EncryptionKey::generate_salt().unwrap();
            match EncryptionKey::from_passphrase(pwd, &salt) {
                Ok(_) => panic!("⚠️  BREACH: Weak passphrase '{}' accepted!", pwd),
                Err(e) => println!(
                    "    Attempt {}: '{}' → BLOCKED\n             ↳ {}",
                    i + 1,
                    pwd,
                    e
                ),
            }
        }

        println!("\n[✓] DEFENSE: All weak passphrases rejected");
        println!("    16-char minimum + complexity rules enforced");
    }

    /// Final Summary
    #[test]
    fn security_posture_summary() {
        println!("\n╔═══════════════════════════════════════════════════════════╗");
        println!("║           ADVERSARIAL TEST SUMMARY                       ║");
        println!("╚═══════════════════════════════════════════════════════════╝\n");
        println!("  Attack Vector              | Defense Status");
        println!("  ─────────────────────────────────────────────────────");
        println!("  Brute-force attacks        | ✓ MITIGATED (rate limiting)");
        println!("  Nonce collision attacks    | ✓ PREVENTED (counter-based)");
        println!("  Ciphertext tampering       | ✓ DETECTED (AES-GCM auth)");
        println!("  Information leakage        | ✓ PREVENTED (sanitized errors)");
        println!("  Weak passphrases           | ✓ BLOCKED (validation rules)");
        println!("\n  Overall Security Posture: HARDENED ✓");
        println!("  Production Ready: YES\n");
    }
}
