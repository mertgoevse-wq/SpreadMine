//! BIP-84 Native SegWit (P2WPKH) Derivation

use crate::hd::{bip84_path, HdWallet, HdWalletError};
use bitcoin::bip32::{ChildNumber, Xpub};
use bitcoin::Network;
use secp256k1::Secp256k1;
use thiserror::Error;

#[derive(Error, Debug)]
pub enum Bip84Error {
    #[error("Invalid coin type: {0}")]
    InvalidCoinType(String),
    #[error("Invalid account index: {0}")]
    InvalidAccountIndex(u32),
    #[error("Invalid change index: {0} (must be 0 or 1)")]
    InvalidChangeIndex(u32),
    #[error("Invalid address index: {0}")]
    InvalidAddressIndex(u32),
    #[error("HdWallet error: {0}")]
    HdWallet(#[from] HdWalletError),
    #[error("Bitcoin BIP-32 error: {0}")]
    BitcoinBip32(String),
}

/// Bitcoin coin type for BIP-84
pub const BITCOIN_COIN_TYPE: u32 = 0;
/// Testnet coin type for BIP-84
pub const TESTNET_COIN_TYPE: u32 = 1;

/// BIP-84 Account for Native SegWit (P2WPKH) addresses
#[derive(Debug, Clone)]
pub struct Bip84Account {
    wallet: HdWallet,
    coin_type: u32,
    account: u32,
}

impl Bip84Account {
    /// Create a new BIP-84 account
    pub fn new(wallet: HdWallet, coin_type: u32, account: u32) -> Result<Self, Bip84Error> {
        if account >= (1u32 << 31) {
            return Err(Bip84Error::InvalidAccountIndex(account));
        }
        Ok(Bip84Account {
            wallet,
            coin_type,
            account,
        })
    }

    /// Get external (receiving) P2WPKH address at index
    pub fn external_address(
        &self,
        address_index: u32,
    ) -> Result<(bitcoin::bip32::Xpriv, bitcoin::Address), Bip84Error> {
        let path = bip84_path(self.coin_type, self.account, 0, address_index)?;
        self.wallet
            .derive_segwit_address(&path)
            .map_err(Bip84Error::HdWallet)
    }

    /// Get internal (change) P2WPKH address at index
    pub fn internal_address(
        &self,
        address_index: u32,
    ) -> Result<(bitcoin::bip32::Xpriv, bitcoin::Address), Bip84Error> {
        let path = bip84_path(self.coin_type, self.account, 1, address_index)?;
        self.wallet
            .derive_segwit_address(&path)
            .map_err(Bip84Error::HdWallet)
    }

    /// Derive extended public key for external chain (for watch-only)
    pub fn external_xpub(&self) -> Result<Xpub, Bip84Error> {
        let secp = Secp256k1::new();
        let path = bip84_path(self.coin_type, self.account, 0, 0)?;
        let child_priv = self.wallet.derive_priv(&path)?;
        let child_pub = Xpub::from_priv(&secp, &child_priv);
        let child_num =
            ChildNumber::from_normal_idx(0).map_err(|e| Bip84Error::BitcoinBip32(e.to_string()))?;
        child_pub
            .ckd_pub(&secp, child_num)
            .map_err(|e| Bip84Error::BitcoinBip32(e.to_string()))
    }

    /// Derive extended public key for internal chain (for watch-only)
    pub fn internal_xpub(&self) -> Result<Xpub, Bip84Error> {
        let secp = Secp256k1::new();
        let path = bip84_path(self.coin_type, self.account, 1, 0)?;
        let child_priv = self.wallet.derive_priv(&path)?;
        let child_pub = Xpub::from_priv(&secp, &child_priv);
        let child_num =
            ChildNumber::from_normal_idx(0).map_err(|e| Bip84Error::BitcoinBip32(e.to_string()))?;
        child_pub
            .ckd_pub(&secp, child_num)
            .map_err(|e| Bip84Error::BitcoinBip32(e.to_string()))
    }

    /// Get the account index
    pub fn account_index(&self) -> u32 {
        self.account
    }

    /// Get the coin type
    pub fn coin_type(&self) -> u32 {
        self.coin_type
    }
}

/// BIP-84 Wallet managing multiple accounts (Native SegWit)
#[derive(Debug, Clone)]
pub struct Bip84Wallet {
    wallet: HdWallet,
    coin_type: u32,
}

impl Bip84Wallet {
    /// Create a new BIP-84 wallet
    pub fn new(wallet: HdWallet, coin_type: u32) -> Self {
        Bip84Wallet { wallet, coin_type }
    }

    /// Create from seed
    pub fn from_seed(seed: &[u8], coin_type: u32, network: Network) -> Result<Self, HdWalletError> {
        let wallet = HdWallet::from_seed(seed, network)?;
        Ok(Bip84Wallet::new(wallet, coin_type))
    }

    /// Get account at index
    pub fn account(&self, account: u32) -> Result<Bip84Account, Bip84Error> {
        Bip84Account::new(self.wallet.clone(), self.coin_type, account)
    }

    /// Get the master wallet
    pub fn master_wallet(&self) -> &HdWallet {
        &self.wallet
    }

    /// Get the coin type
    pub fn coin_type(&self) -> u32 {
        self.coin_type
    }

    /// Get network
    pub fn network(&self) -> Network {
        self.wallet.network()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bitcoin::Network;

    #[test]
    fn test_bip84_wallet_creation() {
        let seed = [0u8; 64];
        let bip84_wallet =
            Bip84Wallet::from_seed(&seed, BITCOIN_COIN_TYPE, Network::Bitcoin).unwrap();
        assert_eq!(bip84_wallet.coin_type(), 0);
        assert_eq!(bip84_wallet.network(), Network::Bitcoin);
    }

    #[test]
    fn test_bip84_account() {
        let seed = [0u8; 64];
        let bip84_wallet =
            Bip84Wallet::from_seed(&seed, BITCOIN_COIN_TYPE, Network::Bitcoin).unwrap();
        let account = bip84_wallet.account(0).unwrap();
        assert_eq!(account.account_index(), 0);
    }

    #[test]
    fn test_external_address_p2wpkh() {
        let seed = [0u8; 64];
        let bip84_wallet =
            Bip84Wallet::from_seed(&seed, BITCOIN_COIN_TYPE, Network::Bitcoin).unwrap();
        let account = bip84_wallet.account(0).unwrap();
        let (_priv, address) = account.external_address(0).unwrap();
        assert!(!address.to_string().is_empty());
        assert!(address.to_string().starts_with("bc1q")); // Native SegWit mainnet
    }

    #[test]
    fn test_internal_address_p2wpkh() {
        let seed = [0u8; 64];
        let bip84_wallet =
            Bip84Wallet::from_seed(&seed, BITCOIN_COIN_TYPE, Network::Bitcoin).unwrap();
        let account = bip84_wallet.account(0).unwrap();
        let (_priv, address) = account.internal_address(0).unwrap();
        assert!(!address.to_string().is_empty());
        assert!(address.to_string().starts_with("bc1q"));
    }

    #[test]
    fn test_testnet_addresses() {
        let seed = [0u8; 64];
        let bip84_wallet =
            Bip84Wallet::from_seed(&seed, TESTNET_COIN_TYPE, Network::Testnet).unwrap();
        let account = bip84_wallet.account(0).unwrap();
        let (_priv, address) = account.external_address(0).unwrap();
        assert!(!address.to_string().is_empty());
        assert!(address.to_string().starts_with("tb1q")); // Native SegWit testnet
    }

    #[test]
    fn test_multiple_accounts_different_addresses() {
        let seed = [0u8; 64];
        let bip84_wallet =
            Bip84Wallet::from_seed(&seed, BITCOIN_COIN_TYPE, Network::Bitcoin).unwrap();

        let account0 = bip84_wallet.account(0).unwrap();
        let account1 = bip84_wallet.account(1).unwrap();

        let (_, addr0) = account0.external_address(0).unwrap();
        let (_, addr1) = account1.external_address(0).unwrap();

        assert_ne!(addr0, addr1);
    }

    #[test]
    fn test_different_address_indices() {
        let seed = [0u8; 64];
        let bip84_wallet =
            Bip84Wallet::from_seed(&seed, BITCOIN_COIN_TYPE, Network::Bitcoin).unwrap();
        let account = bip84_wallet.account(0).unwrap();

        let (_, addr0) = account.external_address(0).unwrap();
        let (_, addr1) = account.external_address(1).unwrap();
        let (_, addr2) = account.external_address(2).unwrap();

        assert_ne!(addr0, addr1);
        assert_ne!(addr1, addr2);
        assert_ne!(addr0, addr2);
    }
}
