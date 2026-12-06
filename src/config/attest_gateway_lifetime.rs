use serde::{Deserialize, Deserializer, de::Error};

pub(super) fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<u64, D::Error> {
    let cap = u64::deserialize(d)?;
    if !(1..=604800).contains(&cap) {
        return Err(D::Error::custom(
            "attest_gateway_max_lifetime_secs must be 1..=604800",
        ));
    }
    Ok(cap)
}

#[cfg(test)]
mod tests {
    #[test]
    fn gateway_lifetime_config_default_override_and_bounds() {
        let parse = |value: &str| toml::from_str::<crate::config_load::ConfigFile>(value);
        assert_eq!(
            parse("")
                .unwrap()
                .quipu
                .server
                .attest_gateway_max_lifetime_secs,
            900
        );
        for cap in [1, 900, 901, 604800] {
            let config = parse(&format!(
                "[quipu.server]\nattest_gateway_max_lifetime_secs = {cap}"
            ))
            .unwrap();
            assert_eq!(config.quipu.server.attest_gateway_max_lifetime_secs, cap);
        }
        for cap in ["0", "604801", "-1", "'900'"] {
            assert!(
                parse(&format!(
                    "[quipu.server]\nattest_gateway_max_lifetime_secs = {cap}"
                ))
                .is_err()
            );
        }
    }
}
