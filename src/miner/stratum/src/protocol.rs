//! Stratum Protocol Definitions

use serde::de::{self, MapAccess, SeqAccess, Visitor};
use serde::ser::SerializeSeq;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;

/// Stratum V1 mining.subscribe request
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MiningSubscribe {
    pub user_agent: String,
    pub session_id: Option<String>,
}

impl Serialize for MiningSubscribe {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let len = if self.session_id.is_some() { 2 } else { 1 };
        let mut seq = serializer.serialize_seq(Some(len))?;
        seq.serialize_element(&self.user_agent)?;
        if let Some(ref sid) = self.session_id {
            seq.serialize_element(sid)?;
        }
        seq.end()
    }
}

impl<'de> Deserialize<'de> for MiningSubscribe {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct MiningSubscribeVisitor;

        impl<'de> Visitor<'de> for MiningSubscribeVisitor {
            type Value = MiningSubscribe;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a Stratum mining.subscribe array or object")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let user_agent = seq
                    .next_element::<Option<String>>()?
                    .flatten()
                    .unwrap_or_default();
                let session_id = seq.next_element::<Option<String>>()?.flatten();
                while seq.next_element::<de::IgnoredAny>()?.is_some() {}
                Ok(MiningSubscribe {
                    user_agent,
                    session_id,
                })
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut user_agent: Option<String> = None;
                let mut session_id: Option<String> = None;
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "user_agent" => user_agent = Some(map.next_value()?),
                        "session_id" => session_id = map.next_value()?,
                        _ => {
                            let _: de::IgnoredAny = map.next_value()?;
                        }
                    }
                }
                Ok(MiningSubscribe {
                    user_agent: user_agent.ok_or_else(|| de::Error::missing_field("user_agent"))?,
                    session_id,
                })
            }
        }

        deserializer.deserialize_any(MiningSubscribeVisitor)
    }
}

/// Stratum V1 mining.authorize request
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MiningAuthorize {
    pub worker: String,
    pub password: String,
}

impl Serialize for MiningAuthorize {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut seq = serializer.serialize_seq(Some(2))?;
        seq.serialize_element(&self.worker)?;
        seq.serialize_element(&self.password)?;
        seq.end()
    }
}

impl<'de> Deserialize<'de> for MiningAuthorize {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct MiningAuthorizeVisitor;

        impl<'de> Visitor<'de> for MiningAuthorizeVisitor {
            type Value = MiningAuthorize;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a Stratum mining.authorize array or object")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let worker = seq
                    .next_element::<String>()?
                    .ok_or_else(|| de::Error::invalid_length(0, &self))?;
                let password = seq
                    .next_element::<Option<String>>()?
                    .flatten()
                    .unwrap_or_default();
                while seq.next_element::<de::IgnoredAny>()?.is_some() {}
                Ok(MiningAuthorize { worker, password })
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut worker: Option<String> = None;
                let mut password: Option<String> = None;
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "worker" => worker = Some(map.next_value()?),
                        "password" => password = Some(map.next_value()?),
                        _ => {
                            let _: de::IgnoredAny = map.next_value()?;
                        }
                    }
                }
                Ok(MiningAuthorize {
                    worker: worker.ok_or_else(|| de::Error::missing_field("worker"))?,
                    password: password.unwrap_or_default(),
                })
            }
        }

        deserializer.deserialize_any(MiningAuthorizeVisitor)
    }
}

/// Stratum V1 mining.notify
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct MiningNotify {
    pub job_id: String,
    pub prev_hash: String,
    pub coinbase1: String,
    pub coinbase2: String,
    pub merkle_branch: Vec<String>,
    pub version: String,
    pub nbits: String,
    pub ntime: String,
    pub clean_jobs: bool,
}

impl<'de> Deserialize<'de> for MiningNotify {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct MiningNotifyVisitor;

        impl<'de> Visitor<'de> for MiningNotifyVisitor {
            type Value = MiningNotify;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a Stratum mining.notify array or object")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let job_id = seq
                    .next_element::<String>()?
                    .ok_or_else(|| de::Error::invalid_length(0, &self))?;
                let prev_hash = seq
                    .next_element::<String>()?
                    .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                let coinbase1 = seq
                    .next_element::<String>()?
                    .ok_or_else(|| de::Error::invalid_length(2, &self))?;
                let coinbase2 = seq
                    .next_element::<String>()?
                    .ok_or_else(|| de::Error::invalid_length(3, &self))?;
                let merkle_branch = seq
                    .next_element::<Vec<String>>()?
                    .ok_or_else(|| de::Error::invalid_length(4, &self))?;
                let version = seq
                    .next_element::<String>()?
                    .ok_or_else(|| de::Error::invalid_length(5, &self))?;
                let nbits = seq
                    .next_element::<String>()?
                    .ok_or_else(|| de::Error::invalid_length(6, &self))?;
                let ntime = seq
                    .next_element::<String>()?
                    .ok_or_else(|| de::Error::invalid_length(7, &self))?;
                let clean_jobs_val = seq
                    .next_element::<serde_json::Value>()?
                    .ok_or_else(|| de::Error::invalid_length(8, &self))?;
                let clean_jobs = match clean_jobs_val {
                    serde_json::Value::Bool(b) => b,
                    serde_json::Value::Number(n) => n.as_u64().unwrap_or(0) != 0,
                    _ => return Err(de::Error::custom("expected boolean for clean_jobs")),
                };
                while seq.next_element::<de::IgnoredAny>()?.is_some() {}
                Ok(MiningNotify {
                    job_id,
                    prev_hash,
                    coinbase1,
                    coinbase2,
                    merkle_branch,
                    version,
                    nbits,
                    ntime,
                    clean_jobs,
                })
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut job_id = None;
                let mut prev_hash = None;
                let mut coinbase1 = None;
                let mut coinbase2 = None;
                let mut merkle_branch = None;
                let mut version = None;
                let mut nbits = None;
                let mut ntime = None;
                let mut clean_jobs = None;

                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "job_id" => job_id = Some(map.next_value()?),
                        "prev_hash" => prev_hash = Some(map.next_value()?),
                        "coinbase1" => coinbase1 = Some(map.next_value()?),
                        "coinbase2" => coinbase2 = Some(map.next_value()?),
                        "merkle_branch" => merkle_branch = Some(map.next_value()?),
                        "version" => version = Some(map.next_value()?),
                        "nbits" => nbits = Some(map.next_value()?),
                        "ntime" => ntime = Some(map.next_value()?),
                        "clean_jobs" => clean_jobs = Some(map.next_value()?),
                        _ => {
                            let _: de::IgnoredAny = map.next_value()?;
                        }
                    }
                }

                Ok(MiningNotify {
                    job_id: job_id.ok_or_else(|| de::Error::missing_field("job_id"))?,
                    prev_hash: prev_hash.ok_or_else(|| de::Error::missing_field("prev_hash"))?,
                    coinbase1: coinbase1.ok_or_else(|| de::Error::missing_field("coinbase1"))?,
                    coinbase2: coinbase2.ok_or_else(|| de::Error::missing_field("coinbase2"))?,
                    merkle_branch: merkle_branch
                        .ok_or_else(|| de::Error::missing_field("merkle_branch"))?,
                    version: version.ok_or_else(|| de::Error::missing_field("version"))?,
                    nbits: nbits.ok_or_else(|| de::Error::missing_field("nbits"))?,
                    ntime: ntime.ok_or_else(|| de::Error::missing_field("ntime"))?,
                    clean_jobs: clean_jobs.ok_or_else(|| de::Error::missing_field("clean_jobs"))?,
                })
            }
        }

        deserializer.deserialize_any(MiningNotifyVisitor)
    }
}

/// Stratum V1 mining.submit
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MiningSubmit {
    pub worker: String,
    pub job_id: String,
    pub extranonce2: String,
    pub ntime: String,
    pub nonce: String,
}

impl Serialize for MiningSubmit {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut seq = serializer.serialize_seq(Some(5))?;
        seq.serialize_element(&self.worker)?;
        seq.serialize_element(&self.job_id)?;
        seq.serialize_element(&self.extranonce2)?;
        seq.serialize_element(&self.ntime)?;
        seq.serialize_element(&self.nonce)?;
        seq.end()
    }
}

impl<'de> Deserialize<'de> for MiningSubmit {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct MiningSubmitVisitor;

        impl<'de> Visitor<'de> for MiningSubmitVisitor {
            type Value = MiningSubmit;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a Stratum mining.submit array or object")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let worker = seq
                    .next_element::<String>()?
                    .ok_or_else(|| de::Error::invalid_length(0, &self))?;
                let job_id = seq
                    .next_element::<String>()?
                    .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                let extranonce2 = seq
                    .next_element::<String>()?
                    .ok_or_else(|| de::Error::invalid_length(2, &self))?;
                let ntime = seq
                    .next_element::<String>()?
                    .ok_or_else(|| de::Error::invalid_length(3, &self))?;
                let nonce = seq
                    .next_element::<String>()?
                    .ok_or_else(|| de::Error::invalid_length(4, &self))?;
                while seq.next_element::<de::IgnoredAny>()?.is_some() {}
                Ok(MiningSubmit {
                    worker,
                    job_id,
                    extranonce2,
                    ntime,
                    nonce,
                })
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut worker = None;
                let mut job_id = None;
                let mut extranonce2 = None;
                let mut ntime = None;
                let mut nonce = None;
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "worker" => worker = Some(map.next_value()?),
                        "job_id" => job_id = Some(map.next_value()?),
                        "extranonce2" => extranonce2 = Some(map.next_value()?),
                        "ntime" => ntime = Some(map.next_value()?),
                        "nonce" => nonce = Some(map.next_value()?),
                        _ => {
                            let _: de::IgnoredAny = map.next_value()?;
                        }
                    }
                }
                Ok(MiningSubmit {
                    worker: worker.ok_or_else(|| de::Error::missing_field("worker"))?,
                    job_id: job_id.ok_or_else(|| de::Error::missing_field("job_id"))?,
                    extranonce2: extranonce2
                        .ok_or_else(|| de::Error::missing_field("extranonce2"))?,
                    ntime: ntime.ok_or_else(|| de::Error::missing_field("ntime"))?,
                    nonce: nonce.ok_or_else(|| de::Error::missing_field("nonce"))?,
                })
            }
        }

        deserializer.deserialize_any(MiningSubmitVisitor)
    }
}

/// Stratum response
#[derive(Debug, Clone, Serialize)]
pub struct StratumResponse<T> {
    pub id: Option<u64>,
    pub result: Option<T>,
    pub error: Option<StratumError>,
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for StratumResponse<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct StratumResponseVisitor<T>(std::marker::PhantomData<T>);

        impl<'de, T: Deserialize<'de>> Visitor<'de> for StratumResponseVisitor<T> {
            type Value = StratumResponse<T>;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a Stratum JSON-RPC response object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut id: Option<u64> = None;
                let mut result: Option<T> = None;
                let mut error: Option<StratumError> = None;

                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "id" => id = map.next_value()?,
                        "result" => result = map.next_value()?,
                        "error" => error = map.next_value()?,
                        _ => {
                            let _: de::IgnoredAny = map.next_value()?;
                        }
                    }
                }

                Ok(StratumResponse { id, result, error })
            }
        }

        deserializer.deserialize_map(StratumResponseVisitor(std::marker::PhantomData))
    }
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct StratumError {
    pub code: i32,
    pub message: String,
}

impl<'de> Deserialize<'de> for StratumError {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct StratumErrorVisitor;

        impl<'de> Visitor<'de> for StratumErrorVisitor {
            type Value = StratumError;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a Stratum error array [code, message, ...] or object")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let code_val = seq
                    .next_element::<serde_json::Value>()?
                    .ok_or_else(|| de::Error::invalid_length(0, &self))?;
                let code = match code_val {
                    serde_json::Value::Number(n) => n.as_i64().unwrap_or(-1) as i32,
                    serde_json::Value::String(s) => s.parse::<i32>().unwrap_or(-1),
                    _ => -1,
                };
                let message = match seq.next_element::<serde_json::Value>()? {
                    Some(serde_json::Value::String(s)) => s,
                    Some(serde_json::Value::Null) | None => String::new(),
                    Some(other) => other.to_string(),
                };
                while seq.next_element::<de::IgnoredAny>()?.is_some() {}
                Ok(StratumError { code, message })
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut code = None;
                let mut message = None;
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "code" => code = Some(map.next_value()?),
                        "message" => message = Some(map.next_value()?),
                        _ => {
                            let _: de::IgnoredAny = map.next_value()?;
                        }
                    }
                }
                Ok(StratumError {
                    code: code.ok_or_else(|| de::Error::missing_field("code"))?,
                    message: message.unwrap_or_default(),
                })
            }
        }

        deserializer.deserialize_any(StratumErrorVisitor)
    }
}

fn value_to_subscriptions(val: serde_json::Value) -> Vec<Vec<String>> {
    match val {
        serde_json::Value::Array(items) => items
            .into_iter()
            .map(|item| match item {
                serde_json::Value::Array(inner) => inner
                    .into_iter()
                    .map(|el| match el {
                        serde_json::Value::String(s) => s,
                        serde_json::Value::Null => String::new(),
                        other => other.to_string(),
                    })
                    .collect(),
                serde_json::Value::String(s) => vec![s],
                serde_json::Value::Null => Vec::new(),
                other => vec![other.to_string()],
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// Stratum V1 subscribe result
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct SubscribeResult {
    pub subscriptions: Vec<Vec<String>>,
    pub extranonce1: String,
    pub extranonce2_size: u32,
}

impl<'de> Deserialize<'de> for SubscribeResult {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct SubscribeResultVisitor;

        impl<'de> Visitor<'de> for SubscribeResultVisitor {
            type Value = SubscribeResult;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a Stratum subscribe result array or object")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let subs_val = seq
                    .next_element::<serde_json::Value>()?
                    .unwrap_or(serde_json::Value::Null);
                let extranonce1 = seq
                    .next_element::<String>()?
                    .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                let extranonce2_size = seq
                    .next_element::<u32>()?
                    .ok_or_else(|| de::Error::invalid_length(2, &self))?;
                while seq.next_element::<de::IgnoredAny>()?.is_some() {}
                Ok(SubscribeResult {
                    subscriptions: value_to_subscriptions(subs_val),
                    extranonce1,
                    extranonce2_size,
                })
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut subs_val = serde_json::Value::Null;
                let mut extranonce1 = None;
                let mut extranonce2_size = None;
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "subscriptions" => subs_val = map.next_value()?,
                        "extranonce1" => extranonce1 = Some(map.next_value()?),
                        "extranonce2_size" => extranonce2_size = Some(map.next_value()?),
                        _ => {
                            let _: de::IgnoredAny = map.next_value()?;
                        }
                    }
                }
                Ok(SubscribeResult {
                    subscriptions: value_to_subscriptions(subs_val),
                    extranonce1: extranonce1
                        .ok_or_else(|| de::Error::missing_field("extranonce1"))?,
                    extranonce2_size: extranonce2_size
                        .ok_or_else(|| de::Error::missing_field("extranonce2_size"))?,
                })
            }
        }

        deserializer.deserialize_any(SubscribeResultVisitor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_protocol_serialization() {
        let sub = MiningSubscribe {
            user_agent: "SpreadMine/0.1".to_string(),
            session_id: None,
        };
        let json = serde_json::to_string(&sub).unwrap();
        assert_eq!(json, r#"["SpreadMine/0.1"]"#);

        let auth = MiningAuthorize {
            worker: "addr.worker".to_string(),
            password: "x".to_string(),
        };
        assert_eq!(
            serde_json::to_string(&auth).unwrap(),
            r#"["addr.worker","x"]"#
        );

        let submit = MiningSubmit {
            worker: "addr.worker".to_string(),
            job_id: "j1".to_string(),
            extranonce2: "00000001".to_string(),
            ntime: "65432100".to_string(),
            nonce: "deadbeef".to_string(),
        };
        assert_eq!(
            serde_json::to_string(&submit).unwrap(),
            r#"["addr.worker","j1","00000001","65432100","deadbeef"]"#
        );
    }

    #[test]
    fn test_dual_deserialization_arrays_and_objects() {
        // Subscribe from array & object
        let sub_arr: MiningSubscribe = serde_json::from_str(r#"["cpuminer/2.5","sess1"]"#).unwrap();
        assert_eq!(sub_arr.user_agent, "cpuminer/2.5");
        assert_eq!(sub_arr.session_id.as_deref(), Some("sess1"));

        let sub_obj: MiningSubscribe =
            serde_json::from_str(r#"{"user_agent":"SpreadMine/0.1","session_id":null}"#).unwrap();
        assert_eq!(sub_obj.user_agent, "SpreadMine/0.1");
        assert_eq!(sub_obj.session_id, None);

        // Authorize from array & object
        let auth_arr: MiningAuthorize = serde_json::from_str(r#"["w1","p1"]"#).unwrap();
        assert_eq!(auth_arr.worker, "w1");
        assert_eq!(auth_arr.password, "p1");
        let auth_obj: MiningAuthorize =
            serde_json::from_str(r#"{"worker":"w2","password":"p2"}"#).unwrap();
        assert_eq!(auth_obj.worker, "w2");

        // Submit from array & object
        let submit_arr: MiningSubmit = serde_json::from_str(r#"["w","j","e2","nt","no"]"#).unwrap();
        assert_eq!(submit_arr.nonce, "no");
        let submit_obj: MiningSubmit = serde_json::from_str(
            r#"{"worker":"w","job_id":"j","extranonce2":"e2","ntime":"nt","nonce":"no"}"#,
        )
        .unwrap();
        assert_eq!(submit_obj, submit_arr);

        // MiningNotify from Stratum V1 array & object
        let notify_arr: MiningNotify = serde_json::from_str(
            r#"["job1","0000","0100","ffff",["aa","bb"],"20000000","1d00ffff","65432100",true]"#,
        )
        .unwrap();
        assert_eq!(notify_arr.job_id, "job1");
        assert_eq!(notify_arr.merkle_branch, vec!["aa", "bb"]);
        assert!(notify_arr.clean_jobs);

        let notify_obj: MiningNotify =
            serde_json::from_str(&serde_json::to_string(&notify_arr).unwrap()).unwrap();
        assert_eq!(notify_obj, notify_arr);

        // SubscribeResult with nested Stratum V1 arrays & object
        let sr_nested: SubscribeResult = serde_json::from_str(
            r#"[[["mining.set_difficulty","deadbeef"],["mining.notify","deadbeef"]],"08000002",4]"#,
        )
        .unwrap();
        assert_eq!(sr_nested.extranonce1, "08000002");
        assert_eq!(sr_nested.extranonce2_size, 4);
        assert_eq!(sr_nested.subscriptions.len(), 2);

        let sr_deep: SubscribeResult = serde_json::from_str(
            r#"[[[["mining.notify","1"]],["mining.set_difficulty",123]],"abcd",8]"#,
        )
        .unwrap();
        assert_eq!(sr_deep.extranonce1, "abcd");
        assert_eq!(sr_deep.extranonce2_size, 8);

        let sr_obj: SubscribeResult = serde_json::from_str(
            r#"{"subscriptions":[["mining.notify","1"]],"extranonce1":"ef01","extranonce2_size":4}"#,
        )
        .unwrap();
        assert_eq!(sr_obj.extranonce1, "ef01");

        // StratumResponse with null id and array error
        let resp: StratumResponse<bool> =
            serde_json::from_str(r#"{"id":null,"result":false,"error":[24,"Unauthorized",null]}"#)
                .unwrap();
        assert_eq!(resp.id, None);
        assert_eq!(resp.result, Some(false));
        assert_eq!(
            resp.error,
            Some(StratumError {
                code: 24,
                message: "Unauthorized".to_string()
            })
        );
    }
}
