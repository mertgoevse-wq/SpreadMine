//! BIP-32 Hierarchical Deterministic Wallet

use bitcoin::bip32::{ChildNumber, DerivationPath, Fingerprint, Xpriv, Xpub};
use bitcoin::CompressedPublicKey;
use bitcoin::Network;
use bitcoin::PublicKey;
use secp256k1::Secp256k1;
use thiserror::Error;

#[derive(Error, Debug)]
pub enum HdWalletError {
    #[error("Invalid derivation path: {0}")]
    InvalidPath(String),
    #[error("Invalid extended key: {0}")]
    InvalidExtendedKey(String),
    #[error("Secp256k1 error: {0}")]
    Secp256k1(#[from] secp256k1::Error),
    #[error("Bitcoin BIP-32 error: {0}")]
    BitcoinBip32(String),
}

/// BIP-32 HD Wallet for mining reward addresses
#[derive(Debug, Clone)]
pub struct HdWallet {
    master_extended_priv: Xpriv,
    network: Network,
}

impl HdWallet {
    /// Create HD wallet from master extended private key
    pub fn from_master_key(
        master_extended_priv: Xpriv,
        network: Network,
    ) -> Result<Self, HdWalletError> {
        Ok(HdWallet {
            master_extended_priv,
            network,
        })
    }

    /// Create HD wallet from mnemonic seed (BIP-39)
    pub fn from_seed(seed: &[u8], network: Network) -> Result<Self, HdWalletError> {
        let _secp = Secp256k1::new();
        let master_extended_priv = Xpriv::new_master(network, seed)
            .map_err(|e| HdWalletError::BitcoinBip32(e.to_string()))?;
        Ok(HdWallet {
            master_extended_priv,
            network,
        })
    }

    /// Get master fingerprint
    pub fn master_fingerprint(&self) -> Fingerprint {
        let secp = Secp256k1::new();
        self.master_extended_priv.fingerprint(&secp)
    }

    /// Derive child private key at path
    pub fn derive_priv(&self, path: &DerivationPath) -> Result<Xpriv, HdWalletError> {
        let secp = Secp256k1::new();
        self.master_extended_priv
            .derive_priv(&secp, path)
            .map_err(|e| HdWalletError::BitcoinBip32(e.to_string()))
    }

    /// Derive child public key at path
    pub fn derive_pub(&self, path: &DerivationPath) -> Result<Xpub, HdWalletError> {
        let secp = Secp256k1::new();
        let child_priv = self
            .master_extended_priv
            .derive_priv(&secp, path)
            .map_err(|e| HdWalletError::BitcoinBip32(e.to_string()))?;
        Ok(Xpub::from_priv(&secp, &child_priv))
    }

    /// Derive address at path (returns both private and public)
    pub fn derive_address(
        &self,
        path: &DerivationPath,
    ) -> Result<(Xpriv, bitcoin::Address), HdWalletError> {
        let secp = Secp256k1::new();
        let child_priv = self
            .master_extended_priv
            .derive_priv(&secp, path)
            .map_err(|e| HdWalletError::BitcoinBip32(e.to_string()))?;
        let child_pub = Xpub::from_priv(&secp, &child_priv);
        // Xpub contains a PublicKey, extract it for p2pkh
        let pubkey: PublicKey = child_pub.public_key.into();
        let address = bitcoin::Address::p2pkh(pubkey, self.network);
        Ok((child_priv, address))
    }

    /// Derive P2WPKH (SegWit) address at path (BIP-84)
    pub fn derive_segwit_address(
        &self,
        path: &DerivationPath,
    ) -> Result<(Xpriv, bitcoin::Address), HdWalletError> {
        let secp = Secp256k1::new();
        let child_priv = self
            .master_extended_priv
            .derive_priv(&secp, path)
            .map_err(|e| HdWalletError::BitcoinBip32(e.to_string()))?;
        let child_pub = Xpub::from_priv(&secp, &child_priv);
        // Xpub contains a PublicKey, extract it for p2wpkh
        let pubkey: PublicKey = child_pub.public_key.into();
        let compressed_pubkey = CompressedPublicKey::try_from(pubkey)
            .map_err(|e| HdWalletError::BitcoinBip32(e.to_string()))?;
        let address = bitcoin::Address::p2wpkh(&compressed_pubkey, self.network);
        Ok((child_priv, address))
    }

    /// Derive Taproot (P2TR) address at path (BIP-86)
    pub fn derive_taproot_address(
        &self,
        path: &DerivationPath,
    ) -> Result<(Xpriv, bitcoin::Address), HdWalletError> {
        let secp = Secp256k1::new();
        let child_priv = self
            .master_extended_priv
            .derive_priv(&secp, path)
            .map_err(|e| HdWalletError::BitcoinBip32(e.to_string()))?;
        let child_pub = Xpub::from_priv(&secp, &child_priv);
        let x_only_pub = child_pub.public_key.x_only_public_key().0;
        let address = bitcoin::Address::p2tr(&secp, x_only_pub, None, self.network);
        Ok((child_priv, address))
    }

    /// Get master extended public key (for watch-only wallets)
    pub fn master_public_key(&self) -> Xpub {
        let secp = Secp256k1::new();
        Xpub::from_priv(&secp, &self.master_extended_priv)
    }

    /// Export master extended private key (use with caution)
    pub fn to_extended_priv(&self) -> Xpriv {
        self.master_extended_priv
    }

    /// Get network
    pub fn network(&self) -> Network {
        self.network
    }
}

/// BIP-44 derivation path: m/44'/coin_type'/account'/change/address_index
pub fn bip44_path(
    coin_type: u32,
    account: u32,
    change: u32,
    address_index: u32,
) -> Result<DerivationPath, HdWalletError> {
    let path = DerivationPath::from(vec![
        ChildNumber::from_hardened_idx(44)
            .map_err(|e| HdWalletError::BitcoinBip32(e.to_string()))?,
        ChildNumber::from_hardened_idx(coin_type)
            .map_err(|e| HdWalletError::BitcoinBip32(e.to_string()))?,
        ChildNumber::from_hardened_idx(account)
            .map_err(|e| HdWalletError::BitcoinBip32(e.to_string()))?,
        ChildNumber::from_normal_idx(change)
            .map_err(|e| HdWalletError::BitcoinBip32(e.to_string()))?,
        ChildNumber::from_normal_idx(address_index)
            .map_err(|e| HdWalletError::BitcoinBip32(e.to_string()))?,
    ]);
    Ok(path)
}

/// BIP-84 derivation path: m/84'/coin_type'/account'/change/address_index (Native SegWit)
pub fn bip84_path(
    coin_type: u32,
    account: u32,
    change: u32,
    address_index: u32,
) -> Result<DerivationPath, HdWalletError> {
    let path = DerivationPath::from(vec![
        ChildNumber::from_hardened_idx(84)
            .map_err(|e| HdWalletError::BitcoinBip32(e.to_string()))?,
        ChildNumber::from_hardened_idx(coin_type)
            .map_err(|e| HdWalletError::BitcoinBip32(e.to_string()))?,
        ChildNumber::from_hardened_idx(account)
            .map_err(|e| HdWalletError::BitcoinBip32(e.to_string()))?,
        ChildNumber::from_normal_idx(change)
            .map_err(|e| HdWalletError::BitcoinBip32(e.to_string()))?,
        ChildNumber::from_normal_idx(address_index)
            .map_err(|e| HdWalletError::BitcoinBip32(e.to_string()))?,
    ]);
    Ok(path)
}

/// BIP-86 derivation path: m/86'/coin_type'/account'/change/address_index (Taproot)
pub fn bip86_path(
    coin_type: u32,
    account: u32,
    change: u32,
    address_index: u32,
) -> Result<DerivationPath, HdWalletError> {
    let path = DerivationPath::from(vec![
        ChildNumber::from_hardened_idx(86)
            .map_err(|e| HdWalletError::BitcoinBip32(e.to_string()))?,
        ChildNumber::from_hardened_idx(coin_type)
            .map_err(|e| HdWalletError::BitcoinBip32(e.to_string()))?,
        ChildNumber::from_hardened_idx(account)
            .map_err(|e| HdWalletError::BitcoinBip32(e.to_string()))?,
        ChildNumber::from_normal_idx(change)
            .map_err(|e| HdWalletError::BitcoinBip32(e.to_string()))?,
        ChildNumber::from_normal_idx(address_index)
            .map_err(|e| HdWalletError::BitcoinBip32(e.to_string()))?,
    ]);
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use bitcoin::Network;

    #[test]
    fn test_hd_wallet_from_seed() {
        let seed = [0u8; 64];
        let wallet = HdWallet::from_seed(&seed, Network::Bitcoin).unwrap();
        assert_eq!(wallet.network(), Network::Bitcoin);
    }

    #[test]
    fn test_bip44_path() {
        let path = bip44_path(0, 0, 0, 0).unwrap(); // Bitcoin mainnet, account 0, external, index 0
        assert_eq!(path.to_string(), "44'/0'/0'/0/0");
    }

    #[test]
    fn test_bip84_path() {
        let path = bip84_path(0, 0, 0, 0).unwrap();
        assert_eq!(path.to_string(), "84'/0'/0'/0/0");
    }

    #[test]
    fn test_bip86_path() {
        let path = bip86_path(0, 0, 0, 0).unwrap();
        assert_eq!(path.to_string(), "86'/0'/0'/0/0");
    }

    #[test]
    fn test_derive_addresses() {
        let seed = [0u8; 64];
        let wallet = HdWallet::from_seed(&seed, Network::Bitcoin).unwrap();
        let path = bip44_path(0, 0, 0, 0).unwrap();

        let (_priv_key, address) = wallet.derive_address(&path).unwrap();
        assert!(!address.to_string().is_empty());

        let (_priv_key_segwit, address_segwit) = wallet.derive_segwit_address(&path).unwrap();
        assert!(!address_segwit.to_string().is_empty());
        assert!(address_segwit.to_string().starts_with("bc1q"));

        let (_priv_key_taproot, address_taproot) = wallet.derive_taproot_address(&path).unwrap();
        assert!(!address_taproot.to_string().is_empty());
        assert!(address_taproot.to_string().starts_with("bc1p"));
    }
}
