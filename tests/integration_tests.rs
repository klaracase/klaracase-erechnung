// SPDX-License-Identifier: AGPL-3.0-only OR LicenseRef-Klaracase-Commercial

use std::ffi::CStr;
use std::io::Write;

use flate2::write::ZlibEncoder;
use flate2::Compression;
use klaracase_erechnung::ffi::{
    klaracase_erechnung_check_iban_mod97, klaracase_erechnung_free_string,
    klaracase_erechnung_validate_hybrid_pdf_json, klaracase_erechnung_validate_json,
};
use klaracase_erechnung::money::parse_amount_cents;
use klaracase_erechnung::{
    check_iban_mod97, validate_hybrid_pdf, validate_xml, Ampel, DecimalNumber, ValidationError,
    MAX_XML_BYTES,
};

const ZUGFERD_CII_MULTI_VAT: &[u8] = br#"<?xml version="1.0" encoding="UTF-8"?>
<rsm:CrossIndustryInvoice
  xmlns:rsm="urn:un:unece:uncefact:data:standard:CrossIndustryInvoice:100"
  xmlns:ram="urn:un:unece:uncefact:data:standard:ReusableAggregateBusinessInformationEntity:100"
  xmlns:udt="urn:un:unece:uncefact:data:standard:UnqualifiedDataType:100">
  <rsm:ExchangedDocumentContext>
    <ram:GuidelineSpecifiedDocumentContextParameter>
      <ram:ID>urn:cen.eu:en16931:2017#compliant#urn:xeinkauf.de:kosit:xrechnung_3.0</ram:ID>
    </ram:GuidelineSpecifiedDocumentContextParameter>
  </rsm:ExchangedDocumentContext>
  <rsm:ExchangedDocument>
    <ram:ID>XR-2026-0042</ram:ID>
    <ram:TypeCode>380</ram:TypeCode>
    <ram:IssueDateTime><udt:DateTimeString format="102">20261115</udt:DateTimeString></ram:IssueDateTime>
  </rsm:ExchangedDocument>
  <rsm:SupplyChainTradeTransaction>
    <ram:IncludedSupplyChainTradeLineItem>
      <ram:AssociatedDocumentLineDocument><ram:LineID>1</ram:LineID></ram:AssociatedDocumentLineDocument>
      <ram:SpecifiedTradeProduct><ram:Name>Enterprise OCR OEM License</ram:Name></ram:SpecifiedTradeProduct>
      <ram:SpecifiedLineTradeAgreement>
        <ram:NetPriceProductTradePrice><ram:ChargeAmount>1000.00</ram:ChargeAmount></ram:NetPriceProductTradePrice>
      </ram:SpecifiedLineTradeAgreement>
      <ram:SpecifiedLineTradeDelivery><ram:BilledQuantity unitCode="C62">1</ram:BilledQuantity></ram:SpecifiedLineTradeDelivery>
      <ram:SpecifiedLineTradeSettlement>
        <ram:ApplicableTradeTax><ram:CategoryCode>S</ram:CategoryCode><ram:RateApplicablePercent>19</ram:RateApplicablePercent></ram:ApplicableTradeTax>
        <ram:SpecifiedTradeSettlementLineMonetarySummation><ram:LineTotalAmount>1000.00</ram:LineTotalAmount></ram:SpecifiedTradeSettlementLineMonetarySummation>
      </ram:SpecifiedLineTradeSettlement>
    </ram:IncludedSupplyChainTradeLineItem>
    <ram:IncludedSupplyChainTradeLineItem>
      <ram:AssociatedDocumentLineDocument><ram:LineID>2</ram:LineID></ram:AssociatedDocumentLineDocument>
      <ram:SpecifiedTradeProduct><ram:Name>Gedrucktes Handbuch</ram:Name></ram:SpecifiedTradeProduct>
      <ram:SpecifiedLineTradeAgreement>
        <ram:NetPriceProductTradePrice><ram:ChargeAmount>100.00</ram:ChargeAmount></ram:NetPriceProductTradePrice>
      </ram:SpecifiedLineTradeAgreement>
      <ram:SpecifiedLineTradeDelivery><ram:BilledQuantity unitCode="C62">1</ram:BilledQuantity></ram:SpecifiedLineTradeDelivery>
      <ram:SpecifiedLineTradeSettlement>
        <ram:ApplicableTradeTax><ram:CategoryCode>S</ram:CategoryCode><ram:RateApplicablePercent>7</ram:RateApplicablePercent></ram:ApplicableTradeTax>
        <ram:SpecifiedTradeSettlementLineMonetarySummation><ram:LineTotalAmount>100.00</ram:LineTotalAmount></ram:SpecifiedTradeSettlementLineMonetarySummation>
      </ram:SpecifiedLineTradeSettlement>
    </ram:IncludedSupplyChainTradeLineItem>
    <ram:ApplicableHeaderTradeAgreement>
      <ram:BuyerReference>991-12345-67</ram:BuyerReference>
      <ram:SellerTradeParty>
        <ram:Name>Nordlicht Software GmbH</ram:Name>
        <ram:PostalTradeAddress>
          <ram:LineOne>Am Sandtorkai 48</ram:LineOne>
          <ram:PostcodeCode>20457</ram:PostcodeCode>
          <ram:CityName>Hamburg</ram:CityName>
          <ram:CountryID>DE</ram:CountryID>
        </ram:PostalTradeAddress>
        <ram:SpecifiedTaxRegistration><ram:ID schemeID="VA">DE299887766</ram:ID></ram:SpecifiedTaxRegistration>
      </ram:SellerTradeParty>
      <ram:BuyerTradeParty><ram:Name>Beispiel AG</ram:Name></ram:BuyerTradeParty>
    </ram:ApplicableHeaderTradeAgreement>
    <ram:ApplicableHeaderTradeSettlement>
      <ram:InvoiceCurrencyCode>EUR</ram:InvoiceCurrencyCode>
      <ram:SpecifiedTradeSettlementPaymentMeans>
        <ram:PayeePartyCreditorFinancialAccount><ram:IBANID>DE89370400440532013000</ram:IBANID></ram:PayeePartyCreditorFinancialAccount>
        <ram:PayeeSpecifiedCreditorFinancialInstitution><ram:BICID>COBADEFFXXX</ram:BICID></ram:PayeeSpecifiedCreditorFinancialInstitution>
      </ram:SpecifiedTradeSettlementPaymentMeans>
      <ram:ApplicableTradeTax>
        <ram:CalculatedAmount>190.00</ram:CalculatedAmount>
        <ram:BasisAmount>1000.00</ram:BasisAmount>
        <ram:CategoryCode>S</ram:CategoryCode>
        <ram:RateApplicablePercent>19</ram:RateApplicablePercent>
      </ram:ApplicableTradeTax>
      <ram:ApplicableTradeTax>
        <ram:CalculatedAmount>7.00</ram:CalculatedAmount>
        <ram:BasisAmount>100.00</ram:BasisAmount>
        <ram:CategoryCode>S</ram:CategoryCode>
        <ram:RateApplicablePercent>7</ram:RateApplicablePercent>
      </ram:ApplicableTradeTax>
      <ram:BillingSpecifiedPeriod>
        <ram:StartDateTime><udt:DateTimeString format="102">20261001</udt:DateTimeString></ram:StartDateTime>
        <ram:EndDateTime><udt:DateTimeString format="102">20261031</udt:DateTimeString></ram:EndDateTime>
      </ram:BillingSpecifiedPeriod>
      <ram:SpecifiedTradePaymentTerms>
        <ram:DueDateDateTime><udt:DateTimeString format="102">20261215</udt:DateTimeString></ram:DueDateDateTime>
      </ram:SpecifiedTradePaymentTerms>
      <ram:SpecifiedTradeSettlementHeaderMonetarySummation>
        <ram:TaxBasisTotalAmount>1100.00</ram:TaxBasisTotalAmount>
        <ram:TaxTotalAmount currencyID="USD">215.00</ram:TaxTotalAmount>
        <ram:TaxTotalAmount currencyID="EUR">197.00</ram:TaxTotalAmount>
        <ram:GrandTotalAmount>1297.00</ram:GrandTotalAmount>
      </ram:SpecifiedTradeSettlementHeaderMonetarySummation>
    </ram:ApplicableHeaderTradeSettlement>
  </rsm:SupplyChainTradeTransaction>
</rsm:CrossIndustryInvoice>"#;

const XRECHNUNG_UBL_INVOICE: &[u8] = br#"<?xml version="1.0" encoding="UTF-8"?>
<ubl:Invoice
  xmlns:ubl="urn:oasis:names:specification:ubl:schema:xsd:Invoice-2"
  xmlns:cac="urn:oasis:names:specification:ubl:schema:xsd:CommonAggregateComponents-2"
  xmlns:cbc="urn:oasis:names:specification:ubl:schema:xsd:CommonBasicComponents-2">
  <cbc:CustomizationID>urn:cen.eu:en16931:2017#compliant#urn:xeinkauf.de:kosit:xrechnung_3.0</cbc:CustomizationID>
  <cbc:ID>UBL-2026-9001</cbc:ID>
  <cbc:IssueDate>2026-11-20</cbc:IssueDate>
  <cbc:DueDate>2026-12-20</cbc:DueDate>
  <cbc:InvoiceTypeCode>380</cbc:InvoiceTypeCode>
  <cbc:DocumentCurrencyCode>EUR</cbc:DocumentCurrencyCode>
  <cbc:BuyerReference>04011000-12345-03</cbc:BuyerReference>
  <cac:InvoicePeriod>
    <cbc:StartDate>2026-11-01</cbc:StartDate>
    <cbc:EndDate>2026-11-30</cbc:EndDate>
  </cac:InvoicePeriod>
  <cac:AccountingSupplierParty>
    <cac:Party>
      <cac:PostalAddress>
        <cbc:StreetName>Rosenthaler Str. 72</cbc:StreetName>
        <cbc:CityName>Berlin</cbc:CityName>
        <cbc:PostalZone>10119</cbc:PostalZone>
        <cac:Country><cbc:IdentificationCode>DE</cbc:IdentificationCode></cac:Country>
      </cac:PostalAddress>
      <cac:PartyTaxScheme>
        <cbc:CompanyID>DE999111222</cbc:CompanyID>
        <cac:TaxScheme><cbc:ID>VAT</cbc:ID></cac:TaxScheme>
      </cac:PartyTaxScheme>
      <cac:PartyLegalEntity><cbc:RegistrationName>SpreeBlick Media GmbH</cbc:RegistrationName></cac:PartyLegalEntity>
    </cac:Party>
  </cac:AccountingSupplierParty>
  <cac:AccountingCustomerParty>
    <cac:Party>
      <cac:PartyLegalEntity><cbc:RegistrationName>Land Berlin - Senatsverwaltung</cbc:RegistrationName></cac:PartyLegalEntity>
    </cac:Party>
  </cac:AccountingCustomerParty>
  <cac:PaymentMeans>
    <cbc:PaymentMeansCode>58</cbc:PaymentMeansCode>
    <cac:PayeeFinancialAccount>
      <cbc:ID>DE89 3704 0044 0532 0130 00</cbc:ID>
      <cac:FinancialInstitutionBranch><cbc:ID>COBADEFFXXX</cbc:ID></cac:FinancialInstitutionBranch>
    </cac:PayeeFinancialAccount>
  </cac:PaymentMeans>
  <cac:TaxTotal>
    <cbc:TaxAmount currencyID="EUR">380.00</cbc:TaxAmount>
    <cac:TaxSubtotal>
      <cbc:TaxableAmount currencyID="EUR">2000.00</cbc:TaxableAmount>
      <cbc:TaxAmount currencyID="EUR">380.00</cbc:TaxAmount>
      <cac:TaxCategory>
        <cbc:ID>S</cbc:ID>
        <cbc:Percent>19</cbc:Percent>
        <cac:TaxScheme><cbc:ID>VAT</cbc:ID></cac:TaxScheme>
      </cac:TaxCategory>
    </cac:TaxSubtotal>
  </cac:TaxTotal>
  <cac:LegalMonetaryTotal>
    <cbc:LineExtensionAmount currencyID="EUR">2000.00</cbc:LineExtensionAmount>
    <cbc:TaxExclusiveAmount currencyID="EUR">2000.00</cbc:TaxExclusiveAmount>
    <cbc:TaxInclusiveAmount currencyID="EUR">2380.00</cbc:TaxInclusiveAmount>
    <cbc:PayableAmount currencyID="EUR">2380.00</cbc:PayableAmount>
  </cac:LegalMonetaryTotal>
  <cac:InvoiceLine>
    <cbc:ID>1</cbc:ID>
    <cbc:InvoicedQuantity unitCode="HUR">20</cbc:InvoicedQuantity>
    <cbc:LineExtensionAmount currencyID="EUR">2000.00</cbc:LineExtensionAmount>
    <cac:Item>
      <cbc:Name>Softwareentwicklung Q4</cbc:Name>
      <cac:ClassifiedTaxCategory>
        <cbc:ID>S</cbc:ID>
        <cbc:Percent>19</cbc:Percent>
        <cac:TaxScheme><cbc:ID>VAT</cbc:ID></cac:TaxScheme>
      </cac:ClassifiedTaxCategory>
    </cac:Item>
    <cac:Price><cbc:PriceAmount currencyID="EUR">100.00</cbc:PriceAmount></cac:Price>
  </cac:InvoiceLine>
</ubl:Invoice>"#;

const XRECHNUNG_UBL_CREDITNOTE: &[u8] = br#"<?xml version="1.0" encoding="UTF-8"?>
<ubl:CreditNote
  xmlns:ubl="urn:oasis:names:specification:ubl:schema:xsd:CreditNote-2"
  xmlns:cac="urn:oasis:names:specification:ubl:schema:xsd:CommonAggregateComponents-2"
  xmlns:cbc="urn:oasis:names:specification:ubl:schema:xsd:CommonBasicComponents-2">
  <cbc:CustomizationID>urn:cen.eu:en16931:2017#compliant#urn:xeinkauf.de:kosit:xrechnung_3.0</cbc:CustomizationID>
  <cbc:ID>CN-2026-0007</cbc:ID>
  <cbc:IssueDate>2026-11-22</cbc:IssueDate>
  <cbc:CreditNoteTypeCode>381</cbc:CreditNoteTypeCode>
  <cbc:DocumentCurrencyCode>EUR</cbc:DocumentCurrencyCode>
  <cbc:BuyerReference>991-00001-11</cbc:BuyerReference>
  <cac:AccountingSupplierParty>
    <cac:Party><cac:PartyLegalEntity><cbc:RegistrationName>IsarKlang Digital UG</cbc:RegistrationName></cac:PartyLegalEntity></cac:Party>
  </cac:AccountingSupplierParty>
  <cac:AccountingCustomerParty>
    <cac:Party><cac:PartyLegalEntity><cbc:RegistrationName>Musterkunde GmbH</cbc:RegistrationName></cac:PartyLegalEntity></cac:Party>
  </cac:AccountingCustomerParty>
  <cac:TaxTotal>
    <cbc:TaxAmount currencyID="EUR">0.00</cbc:TaxAmount>
    <cac:TaxSubtotal>
      <cbc:TaxableAmount currencyID="EUR">500.00</cbc:TaxableAmount>
      <cbc:TaxAmount currencyID="EUR">0.00</cbc:TaxAmount>
      <cac:TaxCategory>
        <cbc:ID>AE</cbc:ID>
        <cbc:Percent>0</cbc:Percent>
        <cac:TaxScheme><cbc:ID>VAT</cbc:ID></cac:TaxScheme>
      </cac:TaxCategory>
    </cac:TaxSubtotal>
  </cac:TaxTotal>
  <cac:LegalMonetaryTotal>
    <cbc:TaxExclusiveAmount currencyID="EUR">500.00</cbc:TaxExclusiveAmount>
    <cbc:TaxInclusiveAmount currencyID="EUR">500.00</cbc:TaxInclusiveAmount>
  </cac:LegalMonetaryTotal>
  <cac:CreditNoteLine>
    <cbc:ID>1</cbc:ID>
    <cbc:CreditedQuantity unitCode="C62">1</cbc:CreditedQuantity>
    <cbc:LineExtensionAmount currencyID="EUR">500.00</cbc:LineExtensionAmount>
    <cac:Item><cbc:Name>Gutschrift Reverse Charge</cbc:Name></cac:Item>
    <cac:Price><cbc:PriceAmount currencyID="EUR">500.00</cbc:PriceAmount></cac:Price>
  </cac:CreditNoteLine>
</ubl:CreditNote>"#;

fn build_pdf_with_xml(
    text_lines: &[&str],
    xml_bytes: &[u8],
    att_name: &str,
    compress_xml: bool,
) -> Vec<u8> {
    let mut stream = Vec::new();
    for (idx, line) in text_lines.iter().enumerate() {
        let escaped = line
            .replace('\\', "\\\\")
            .replace('(', "\\(")
            .replace(')', "\\)");
        let y = 780 - (idx * 30);
        stream.extend_from_slice(format!("BT /F1 10 Tf 50 {y} Td ({escaped}) Tj ET\n").as_bytes());
    }

    let (xml_stream, filter_str) = if compress_xml {
        let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
        enc.write_all(xml_bytes).expect("flate write");
        (enc.finish().expect("flate finish"), "/Filter /FlateDecode ")
    } else {
        (xml_bytes.to_vec(), "")
    };

    let mut objs: Vec<Vec<u8>> = Vec::new();
    objs.push(
        format!("<< /Type /Catalog /Pages 2 0 R /Names << /EmbeddedFiles << /Names [({att_name}) 6 0 R] >> >> >>").into_bytes(),
    );
    objs.push(b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec());
    objs.push(
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>"
            .to_vec(),
    );
    objs.push(
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>"
            .to_vec(),
    );
    let mut obj5 = format!("<< /Length {} >>\nstream\n", stream.len()).into_bytes();
    obj5.extend_from_slice(&stream);
    obj5.extend_from_slice(b"\nendstream");
    objs.push(obj5);

    objs.push(
        format!("<< /Type /Filespec /F ({att_name}) /UF ({att_name}) /EF << /F 7 0 R >> >>")
            .into_bytes(),
    );
    let mut obj7 = format!(
        "<< /Type /EmbeddedFile /Subtype /text#2Fxml {filter_str}/Length {} >>\nstream\n",
        xml_stream.len()
    )
    .into_bytes();
    obj7.extend_from_slice(&xml_stream);
    obj7.extend_from_slice(b"\nendstream");
    objs.push(obj7);

    let mut buf = b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n".to_vec();
    let mut offs = Vec::new();
    for (i, o) in objs.iter().enumerate() {
        offs.push(buf.len());
        buf.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
        buf.extend_from_slice(o);
        buf.extend_from_slice(b"\nendobj\n");
    }
    let xref = buf.len();
    buf.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
    for off in offs {
        buf.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
    }
    buf.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objs.len() + 1
        )
        .as_bytes(),
    );
    buf
}

#[test]
fn test_zugferd_cii_multi_vat_and_currency_id_matching() {
    let report = validate_xml(ZUGFERD_CII_MULTI_VAT).expect("valid CII");
    assert!(report.ok);
    assert_eq!(report.ampel, Ampel::Green);
    assert!(report.errors.is_empty());
    assert!(report.warnings.is_empty());

    let inv = &report.invoice;
    assert_eq!(inv.erechnung_format, "xrechnung_cii");
    assert_eq!(inv.erechnung_profile, "XRECHNUNG");
    assert_eq!(inv.invoice_number.as_deref(), Some("XR-2026-0042"));
    assert_eq!(inv.issue_date.as_deref(), Some("15.11.2026"));
    assert_eq!(inv.due_date.as_deref(), Some("15.12.2026"));
    assert_eq!(
        inv.service_period.as_deref(),
        Some("01.10.2026 - 31.10.2026")
    );
    assert_eq!(inv.buyer_reference.as_deref(), Some("991-12345-67"));
    assert_eq!(inv.vendor_ust_id.as_deref(), Some("DE299887766"));
    assert_eq!(inv.vendor_iban.as_deref(), Some("DE89370400440532013000"));
    assert_eq!(inv.total_net_cents, 110_000);
    // Selected EUR TaxTotalAmount (19700), NOT the USD duplicate (21500)
    assert_eq!(inv.total_vat_cents, 19_700);
    assert_eq!(inv.total_gross_cents, 129_700);
    assert_eq!(inv.vat_breakdown.len(), 2);
    assert_eq!(inv.line_items.len(), 2);
}

#[test]
fn test_ubl_invoice_and_creditnote_reverse_charge() {
    let rep_inv = validate_xml(XRECHNUNG_UBL_INVOICE).expect("valid UBL invoice");
    assert_eq!(rep_inv.ampel, Ampel::Green);
    assert_eq!(rep_inv.invoice.erechnung_format, "xrechnung_ubl_invoice");
    assert_eq!(rep_inv.invoice.total_net_cents, 200_000);
    assert_eq!(rep_inv.invoice.total_vat_cents, 38_000);
    assert_eq!(rep_inv.invoice.total_gross_cents, 238_000);
    assert_eq!(
        rep_inv.invoice.line_items[0].quantity,
        DecimalNumber::Int(20)
    );

    let rep_cn = validate_xml(XRECHNUNG_UBL_CREDITNOTE).expect("valid UBL credit note");
    assert_eq!(rep_cn.ampel, Ampel::Green);
    assert_eq!(rep_cn.invoice.erechnung_format, "xrechnung_ubl_creditnote");
    assert!(rep_cn.invoice.is_credit_note);
    assert!(rep_cn.invoice.reverse_charge);
    assert_eq!(rep_cn.invoice.total_net_cents, -50_000);
    assert_eq!(rep_cn.invoice.total_vat_cents, 0);
    assert_eq!(rep_cn.invoice.total_gross_cents, -50_000);
    assert_eq!(rep_cn.invoice.line_items[0].net_cents, -50_000);
}

#[test]
fn test_cii_typecode_381_384_and_decimal_round_half_up() {
    assert_eq!(parse_amount_cents(Some("1.005")), Some(101));
    assert_eq!(parse_amount_cents(Some("-1.005")), Some(-101));
    assert_eq!(parse_amount_cents(Some("19.995")), Some(2000));
    assert_eq!(parse_amount_cents(Some("0.145")), Some(15));

    let cii_381 = String::from_utf8(ZUGFERD_CII_MULTI_VAT.to_vec())
        .unwrap()
        .replace(
            "<ram:TypeCode>380</ram:TypeCode>",
            "<ram:TypeCode>381</ram:TypeCode>",
        );
    let rep = validate_xml(cii_381.as_bytes()).expect("valid 381");
    assert!(rep.invoice.is_credit_note);
    assert_eq!(rep.invoice.total_net_cents, -110_000);
    assert_eq!(rep.invoice.total_vat_cents, -19_700);
    assert_eq!(rep.invoice.total_gross_cents, -129_700);
    assert_eq!(rep.ampel, Ampel::Green);

    let cii_384 = String::from_utf8(ZUGFERD_CII_MULTI_VAT.to_vec())
        .unwrap()
        .replace(
            "<ram:TypeCode>380</ram:TypeCode>",
            "<ram:TypeCode>384</ram:TypeCode>",
        );
    let rep384 = validate_xml(cii_384.as_bytes()).expect("valid 384");
    assert!(rep384.invoice.is_credit_note);
    assert_eq!(rep384.invoice.total_gross_cents, -129_700);

    // Already-negative credit note values must NEVER be double-negated
    let already_neg = String::from_utf8(XRECHNUNG_UBL_CREDITNOTE.to_vec())
        .unwrap()
        .replace(">500.00<", ">-500.00<");
    let rep_neg = validate_xml(already_neg.as_bytes()).expect("already negative CN");
    assert!(rep_neg.invoice.is_credit_note);
    assert_eq!(rep_neg.invoice.total_net_cents, -50_000);
    assert_eq!(rep_neg.invoice.total_gross_cents, -50_000);
    assert_eq!(rep_neg.invoice.vat_breakdown[0].net_cents, -50_000);
    assert_eq!(rep_neg.invoice.line_items[0].net_cents, -50_000);

    // Categories E, Z, K, G, O must NEVER set reverse_charge = true (only AE)
    for cat in ["E", "Z", "K", "G", "O"] {
        let xml = String::from_utf8(XRECHNUNG_UBL_CREDITNOTE.to_vec())
            .unwrap()
            .replace("<cbc:ID>AE</cbc:ID>", &format!("<cbc:ID>{cat}</cbc:ID>"));
        let rep_cat = validate_xml(xml.as_bytes()).expect("non-AE category");
        assert!(
            !rep_cat.invoice.reverse_charge,
            "category {cat} must not set reverse_charge"
        );
    }
}

#[test]
fn test_en16931_validation_rules() {
    // Missing Leitweg-ID on XRechnung -> informational `info` only, stays GREEN (BMF 15.10.2025, Rn. 35a)
    let no_lw = String::from_utf8(XRECHNUNG_UBL_INVOICE.to_vec())
        .unwrap()
        .replace(
            "<cbc:BuyerReference>04011000-12345-03</cbc:BuyerReference>",
            "",
        );
    let rep_lw = validate_xml(no_lw.as_bytes()).expect("parsed");
    assert!(rep_lw.ok);
    assert_eq!(rep_lw.ampel, Ampel::Green);
    assert!(rep_lw.errors.is_empty());
    assert!(rep_lw.warnings.is_empty());
    assert!(rep_lw
        .info
        .iter()
        .any(|i| i.contains("BR-DE-15") && i.contains("BMF 15.10.2025")));

    // Broken BR-CO-15 math -> RED
    let bad_math = String::from_utf8(XRECHNUNG_UBL_INVOICE.to_vec())
        .unwrap()
        .replace("2380.00", "2500.00");
    let rep_bad = validate_xml(bad_math.as_bytes()).expect("parsed");
    assert!(!rep_bad.ok);
    assert_eq!(rep_bad.ampel, Ampel::Red);
    assert!(rep_bad.errors.iter().any(|e| e.contains("BR-CO-15")));

    // Invalid IBAN -> RED (BT-84)
    let bad_iban = String::from_utf8(XRECHNUNG_UBL_INVOICE.to_vec())
        .unwrap()
        .replace("DE89 3704 0044 0532 0130 00", "DE00 3704 0044 0532 0130 00");
    let rep_iban = validate_xml(bad_iban.as_bytes()).expect("parsed");
    assert!(!rep_iban.ok);
    assert_eq!(rep_iban.ampel, Ampel::Red);
    assert!(rep_iban.errors.iter().any(|e| e.contains("BT-84")));
}

#[test]
fn test_xxe_and_oversized_payload_rejected() {
    let xxe = br#"<?xml version="1.0"?>
    <!DOCTYPE foo [ <!ENTITY xxe SYSTEM "file:///etc/passwd"> ]>
    <rsm:CrossIndustryInvoice xmlns:rsm="urn:un:unece:uncefact:data:standard:CrossIndustryInvoice:100">
      <rsm:ExchangedDocument><ram:ID xmlns:ram="x">&xxe;</ram:ID></rsm:ExchangedDocument>
    </rsm:CrossIndustryInvoice>"#;
    assert_eq!(
        validate_xml(xxe),
        Err(ValidationError::UnsafeXmlDeclaration)
    );

    let mixed_case_entity = b"<?xml version=\"1.0\"?><!eNtItY x \"y\"><Invoice/>";
    assert_eq!(
        validate_xml(mixed_case_entity),
        Err(ValidationError::UnsafeXmlDeclaration)
    );

    let oversized = vec![b' '; MAX_XML_BYTES + 1];
    assert_eq!(
        validate_xml(&oversized),
        Err(ValidationError::PayloadTooLarge {
            actual_bytes: MAX_XML_BYTES + 1,
            max_bytes: MAX_XML_BYTES,
        })
    );
}

#[test]
fn test_iban_mod97() {
    assert!(check_iban_mod97("DE89370400440532013000"));
    assert!(check_iban_mod97("DE89 3704 0044 0532 0130 00"));
    assert!(check_iban_mod97("de44 5001 0517 5407 3249 31"));
    assert!(check_iban_mod97("AT611904300234573201"));
    assert!(!check_iban_mod97("DE00370400440532013000"));
    assert!(!check_iban_mod97("DE8937040044053201300")); // 21 chars
    assert!(!check_iban_mod97(""));
}

#[test]
fn test_hybrid_pdf_clean_and_consistency_checks() {
    // 1. Clean PDF (raw embedded XML + pure-Rust visual text fallback)
    let clean_pdf = build_pdf_with_xml(
        &[
            "Nordlicht Software GmbH - Rechnung XR-2026-0042",
            "USt-IdNr.: DE299887766",
            "Datum: 15.11.2026 Netto 1.100,00 EUR USt 197,00 EUR",
            "Gesamtbetrag 1.297,00 EUR",
            "IBAN DE89 3704 0044 0532 0130 00",
        ],
        ZUGFERD_CII_MULTI_VAT,
        "factur-x.xml",
        false,
    );
    let rep_clean = validate_hybrid_pdf(&clean_pdf, None).expect("clean hybrid PDF");
    assert_eq!(rep_clean.ampel, Ampel::Green);
    assert!(rep_clean.visual_crosscheck_performed);
    assert!(rep_clean.tamper_flags.is_empty());
    assert_eq!(rep_clean.attachment_name.as_deref(), Some("factur-x.xml"));

    // 2. FlateDecode compressed embedded XML + explicit tampered visual text (gross mismatch)
    let flate_pdf = build_pdf_with_xml(
        &["Gesamtbetrag 999,00 EUR"],
        ZUGFERD_CII_MULTI_VAT,
        "factur-x.xml",
        true,
    );
    let rep_gross = validate_hybrid_pdf(
        &flate_pdf,
        Some("Rechnung XR-2026-0042\nGesamtbetrag 999,00 EUR\nIBAN DE89 3704 0044 0532 0130 00"),
    )
    .expect("flate hybrid PDF");
    assert_eq!(rep_gross.ampel, Ampel::Amber);
    assert_eq!(rep_gross.invoice.total_gross_cents, 129_700);
    assert!(rep_gross
        .tamper_flags
        .contains(&"VISUAL_GROSS_MISMATCH".to_string()));

    // 3. Polyglot IBAN-swap tamper
    let rep_iban = validate_hybrid_pdf(
        &flate_pdf,
        Some("Rechnung XR-2026-0042\nGesamtbetrag 1.297,00 EUR\nIBAN DE44 5001 0517 5407 3249 31"),
    )
    .expect("iban tamper PDF");
    assert_eq!(rep_iban.ampel, Ampel::Amber);
    assert!(rep_iban
        .tamper_flags
        .contains(&"VISUAL_IBAN_MISMATCH".to_string()));

    // 4. Currency tamper (XML EUR vs visual USD)
    let rep_curr = validate_hybrid_pdf(
        &flate_pdf,
        Some("Invoice XR-2026-0042\nTotal USD 1,297.00\n$1297.00 USD"),
    )
    .expect("currency tamper PDF");
    assert_eq!(rep_curr.ampel, Ampel::Amber);
    assert!(rep_curr
        .tamper_flags
        .contains(&"VISUAL_CURRENCY_MISMATCH".to_string()));

    // 5. SEPA direct-debit line with customer IBAN must NOT trigger false IBAN mismatch
    let rep_sepa = validate_hybrid_pdf(
        &flate_pdf,
        Some(
            "Rechnung XR-2026-0042\nDatum 15.11.2026\nUSt-IdNr. DE299887766\nNetto 1.100,00 EUR USt 197,00 EUR\nGesamtbetrag 1.297,00 EUR\nAbbuchung von Ihrem Konto per SEPA-Lastschrift DE44 5001 0517 5407 3249 31",
        ),
    )
    .expect("sepa line ignored");
    assert_eq!(rep_sepa.ampel, Ampel::Green);
    assert!(rep_sepa.tamper_flags.is_empty());
}

#[test]
fn test_c_abi_ffi_roundtrip() {
    unsafe {
        let ptr = klaracase_erechnung_validate_json(
            ZUGFERD_CII_MULTI_VAT.as_ptr(),
            ZUGFERD_CII_MULTI_VAT.len(),
        );
        assert!(!ptr.is_null());
        let json = CStr::from_ptr(ptr).to_str().expect("utf8").to_string();
        klaracase_erechnung_free_string(ptr);

        let val: serde_json::Value = serde_json::from_str(&json).expect("valid json");
        assert_eq!(val["ampel"], "green");
        assert_eq!(val["invoice"]["total_gross_cents"], 129_700);

        let pdf = build_pdf_with_xml(
            &["Gesamtbetrag 999,00 EUR"],
            ZUGFERD_CII_MULTI_VAT,
            "factur-x.xml",
            true,
        );
        let p_ptr = klaracase_erechnung_validate_hybrid_pdf_json(
            pdf.as_ptr(),
            pdf.len(),
            std::ptr::null(),
            0,
        );
        assert!(!p_ptr.is_null());
        let p_json = CStr::from_ptr(p_ptr).to_str().expect("utf8").to_string();
        klaracase_erechnung_free_string(p_ptr);

        let p_val: serde_json::Value = serde_json::from_str(&p_json).expect("valid json");
        assert_eq!(p_val["ampel"], "amber");
        assert_eq!(p_val["tamper_flags"][0], "VISUAL_GROSS_MISMATCH");

        let iban = b"DE89 3704 0044 0532 0130 00";
        assert!(klaracase_erechnung_check_iban_mod97(
            iban.as_ptr(),
            iban.len()
        ));
        assert!(!klaracase_erechnung_check_iban_mod97(std::ptr::null(), 0));
        klaracase_erechnung_free_string(std::ptr::null_mut());
    }
}

#[test]
fn test_single_bt_et_polyglot_pdf_catches_gross_and_iban_tamper_with_visual_text_none() {
    // Realistic single BT..ET block with Td positioning and WinAnsi 0x80 Euro byte
    let mut stream = Vec::new();
    stream.extend_from_slice(b"BT /F1 10 Tf 50 780 Td ");
    stream.extend_from_slice(b"(Nordlicht Software GmbH) Tj 0 -20 Td ");
    stream.extend_from_slice(b"(Gesamtbetrag) Tj 200 0 Td (999,00 \x80) Tj 0 -20 Td ");
    stream.extend_from_slice(b"(IBAN) Tj 80 0 Td (DE44 5001 0517 5407 3249 31) Tj 0 -20 Td ");
    stream.extend_from_slice(
        b"(SEPA-Lastschrift Abbuchung von Ihrem Konto DE89 3704 0044 0532 0130 00) Tj ET",
    );

    let mut objs: Vec<Vec<u8>> = vec![
        b"<< /Type /Catalog /Pages 2 0 R /Names << /EmbeddedFiles << /Names [(factur-x.xml) 6 0 R] >> >> >>"
            .to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Contents 5 0 R >>".to_vec(),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec(),
    ];
    let mut obj5 = format!("<< /Length {} >>\nstream\n", stream.len()).into_bytes();
    obj5.extend_from_slice(&stream);
    obj5.extend_from_slice(b"\nendstream");
    objs.push(obj5);
    // Indirect /EF 8 0 R reference + /Length1 trap on embedded stream
    objs.push(b"<< /Type /Filespec /F (factur-x.xml) /EF 8 0 R >>".to_vec());
    let mut xml_with_comment = b"<!-- comment before xml -->\n".to_vec();
    xml_with_comment.extend_from_slice(
        &ZUGFERD_CII_MULTI_VAT[ZUGFERD_CII_MULTI_VAT
            .windows(2)
            .position(|w| w == b"?>")
            .unwrap()
            + 2..],
    );
    let mut obj7 = format!(
        "<< /Length1 999999 /Length {} >>\nstream\n",
        xml_with_comment.len()
    )
    .into_bytes();
    obj7.extend_from_slice(&xml_with_comment);
    obj7.extend_from_slice(b"\nendstream");
    objs.push(obj7);
    objs.push(b"<< /F 7 0 R >>".to_vec());

    let mut pdf = b"%PDF-1.4\n".to_vec();
    for (i, o) in objs.iter().enumerate() {
        pdf.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
        pdf.extend_from_slice(o);
        pdf.extend_from_slice(b"\nendobj\n");
    }
    pdf.extend_from_slice(b"%%EOF\n");

    let rep = validate_hybrid_pdf(&pdf, None).expect("polyglot parsed via indirect /EF");
    assert_eq!(rep.ampel, Ampel::Amber);
    assert!(rep.visual_crosscheck_performed);
    assert!(
        rep.tamper_flags
            .contains(&"VISUAL_GROSS_MISMATCH".to_string()),
        "flags: {:?}",
        rep.tamper_flags
    );
    assert!(
        rep.tamper_flags
            .contains(&"VISUAL_IBAN_MISMATCH".to_string()),
        "flags: {:?}",
        rep.tamper_flags
    );
    assert_eq!(rep.invoice.total_gross_cents, 129_700);
}

#[test]
fn test_flate_zip_bomb_attachment_propagates_payload_too_large() {
    // Compress 11 MB of spaces into a tiny FlateDecode stream
    let bomb_raw = vec![b' '; MAX_XML_BYTES + 1_000_000];
    let pdf = build_pdf_with_xml(&["Gesamtbetrag 10,00 EUR"], &bomb_raw, "factur-x.xml", true);
    let err = validate_hybrid_pdf(&pdf, None).expect_err("zip bomb must be rejected");
    assert!(
        matches!(err, ValidationError::PayloadTooLarge { .. }),
        "expected PayloadTooLarge, got {err:?}"
    );
}

#[test]
fn test_extreme_i64_min_and_huge_decimal_never_panics() {
    // -92233720368547758.07 * 100 == i64::MIN + 1 (overflows unchecked i64 addition!)
    let extreme_ubl = String::from_utf8(XRECHNUNG_UBL_INVOICE.to_vec())
        .unwrap()
        .replace("2380.00", "-92233720368547758.07")
        .replace("2000.00", "-92233720368547758.07")
        .replace("380.00", "-92233720368547758.07");
    let mut rep = validate_xml(extreme_ubl.as_bytes()).expect("must not panic on extreme i64");
    assert_eq!(rep.ampel, Ampel::Red);
    assert!(!rep.errors.is_empty());

    // Directly exercise i64::MIN in validate_invoice and crosscheck_xml_with_visual_text
    rep.invoice.total_net_cents = i64::MIN;
    rep.invoice.total_vat_cents = i64::MIN;
    rep.invoice.total_gross_cents = i64::MIN;
    let (errs, _, _) = klaracase_erechnung::validate::validate_invoice(&rep.invoice);
    assert!(!errs.is_empty());
    let cc = klaracase_erechnung::crosscheck::crosscheck_xml_with_visual_text(
        &rep.invoice,
        "Gesamtbetrag 100,00 EUR",
    );
    assert!(cc
        .tamper_flags
        .contains(&"VISUAL_GROSS_MISMATCH".to_string()));

    // Huge out-of-range decimal (exceeds i64) -> cleanly rejected without panic
    let huge_ubl = String::from_utf8(XRECHNUNG_UBL_INVOICE.to_vec())
        .unwrap()
        .replace("2380.00", "99999999999999999999999.99");
    let res = validate_xml(huge_ubl.as_bytes());
    assert!(res.is_err());
}

const SAMPLE_EXPLICIT_VISUAL_TEXT: &str = "\
Mustermann Werkzeuge GmbH
Musterstraße 12 · 40213 Düsseldorf · Deutschland
USt-IdNr.: DE123456789
Rechnungsnummer: RE-2026-4812
Rechnungsdatum: 17.12.2026
Beispielbau Nord GmbH
Nettobetrag (19 % USt) 4.050,42 €
Umsatzsteuer (19 %) 769,58 €
Rechnungsbetrag (Brutto) 4.820,00 €
IBAN: DE89 3704 0044 0532 0130 00 BIC: COBADEFFXXX";

#[test]
fn test_sample_fake_iban_tampered_zugferd_pdf() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/samples/fake-iban-tampered-zugferd.pdf"
    );
    let pdf_bytes = std::fs::read(path).expect("read fake-iban-tampered-zugferd.pdf");

    for visual_opt in [None, Some(SAMPLE_EXPLICIT_VISUAL_TEXT)] {
        let rep =
            validate_hybrid_pdf(&pdf_bytes, visual_opt).expect("validate tampered ZUGFeRD sample");
        assert!(rep.ok, "EN 16931 must pass on tampered sample");
        assert_eq!(rep.ampel, Ampel::Amber);
        assert!(rep.errors.is_empty());
        assert!(rep.warnings.is_empty());
        assert!(rep.info.is_empty());
        assert!(rep.visual_crosscheck_performed);
        assert_eq!(rep.attachment_name.as_deref(), Some("factur-x.xml"));
        assert_eq!(rep.tamper_flags, vec!["VISUAL_IBAN_MISMATCH".to_string()]);
        assert_eq!(rep.visual_warnings.len(), 1);
        assert_eq!(rep.invoice.invoice_number.as_deref(), Some("RE-2026-4812"));
        assert_eq!(
            rep.invoice.vendor_name.as_deref(),
            Some("Mustermann Werkzeuge GmbH")
        );
        assert_eq!(
            rep.invoice.customer_name.as_deref(),
            Some("Beispielbau Nord GmbH")
        );
        assert_eq!(
            rep.invoice.vendor_iban.as_deref(),
            Some("DE44500105175407324931")
        );
        assert_eq!(rep.invoice.total_net_cents, 405_042);
        assert_eq!(rep.invoice.total_vat_cents, 76_958);
        assert_eq!(rep.invoice.total_gross_cents, 482_000);
        assert_eq!(rep.invoice.line_items.len(), 3);
    }
}

#[test]
fn test_sample_valid_zugferd_invoice_pdf() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/samples/valid-zugferd-invoice.pdf"
    );
    let pdf_bytes = std::fs::read(path).expect("read valid-zugferd-invoice.pdf");

    for visual_opt in [None, Some(SAMPLE_EXPLICIT_VISUAL_TEXT)] {
        let rep =
            validate_hybrid_pdf(&pdf_bytes, visual_opt).expect("validate clean ZUGFeRD sample");
        assert!(rep.ok);
        assert_eq!(rep.ampel, Ampel::Green);
        assert!(rep.errors.is_empty());
        assert!(rep.warnings.is_empty());
        assert!(rep.info.is_empty());
        assert!(rep.visual_warnings.is_empty());
        assert!(rep.tamper_flags.is_empty());
        assert!(rep.visual_crosscheck_performed);
        assert_eq!(rep.attachment_name.as_deref(), Some("factur-x.xml"));
        assert_eq!(
            rep.invoice.vendor_iban.as_deref(),
            Some("DE89370400440532013000")
        );
        assert_eq!(rep.invoice.total_gross_cents, 482_000);
    }
}

#[test]
fn test_bmf_visual_consistency_all_new_flags_and_no_false_positives() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/samples/valid-zugferd-invoice.pdf"
    );
    let pdf_bytes = std::fs::read(path).expect("read valid-zugferd-invoice.pdf");

    // 1. VAT total mismatch
    let vat_tampered = SAMPLE_EXPLICIT_VISUAL_TEXT.replace("769,58 €", "100,00 €");
    let rep_vat = validate_hybrid_pdf(&pdf_bytes, Some(&vat_tampered)).expect("vat check");
    assert_eq!(rep_vat.ampel, Ampel::Amber);
    assert_eq!(rep_vat.tamper_flags, vec!["VISUAL_VAT_MISMATCH"]);

    // 2. Net total mismatch
    let net_tampered = SAMPLE_EXPLICIT_VISUAL_TEXT.replace("4.050,42 €", "3.900,00 €");
    let rep_net = validate_hybrid_pdf(&pdf_bytes, Some(&net_tampered)).expect("net check");
    assert_eq!(rep_net.ampel, Ampel::Amber);
    assert_eq!(rep_net.tamper_flags, vec!["VISUAL_NET_MISMATCH"]);

    // 3. Invoice number mismatch
    let num_tampered = SAMPLE_EXPLICIT_VISUAL_TEXT.replace("RE-2026-4812", "RE-2026-9999");
    let rep_num = validate_hybrid_pdf(&pdf_bytes, Some(&num_tampered)).expect("inv num check");
    assert_eq!(rep_num.ampel, Ampel::Amber);
    assert_eq!(rep_num.tamper_flags, vec!["VISUAL_INVOICE_NUMBER_MISMATCH"]);

    // 4. Issue date mismatch
    let date_tampered = SAMPLE_EXPLICIT_VISUAL_TEXT.replace("17.12.2026", "01.11.2026");
    let rep_date = validate_hybrid_pdf(&pdf_bytes, Some(&date_tampered)).expect("date check");
    assert_eq!(rep_date.ampel, Ampel::Amber);
    assert_eq!(rep_date.tamper_flags, vec!["VISUAL_DATE_MISMATCH"]);

    // 5. Seller USt-IdNr. mismatch
    let ust_tampered = SAMPLE_EXPLICIT_VISUAL_TEXT.replace("DE123456789", "DE999888777");
    let rep_ust = validate_hybrid_pdf(&pdf_bytes, Some(&ust_tampered)).expect("ust check");
    assert_eq!(rep_ust.ampel, Ampel::Amber);
    assert_eq!(rep_ust.tamper_flags, vec!["VISUAL_UST_ID_MISMATCH"]);

    // 6. Alternate valid visual formats (written German date, spaced USt-IdNr., lowercase inv no)
    let alt_de = SAMPLE_EXPLICIT_VISUAL_TEXT
        .replace("17.12.2026", "17. Dezember 2026")
        .replace("DE123456789", "DE 123 456 789")
        .replace("RE-2026-4812", "re-2026-4812");
    let rep_alt_de = validate_hybrid_pdf(&pdf_bytes, Some(&alt_de)).expect("alt German check");
    assert_eq!(rep_alt_de.ampel, Ampel::Green);
    assert!(rep_alt_de.tamper_flags.is_empty());

    // 7. ISO date + hyphenated USt-IdNr.
    let alt_iso = SAMPLE_EXPLICIT_VISUAL_TEXT
        .replace("17.12.2026", "2026-12-17")
        .replace("DE123456789", "DE-123-456-789");
    let rep_alt_iso = validate_hybrid_pdf(&pdf_bytes, Some(&alt_iso)).expect("alt ISO check");
    assert_eq!(rep_alt_iso.ampel, Ampel::Green);
    assert!(rep_alt_iso.tamper_flags.is_empty());

    // 8. Anti-false-positive discipline: omitted/zero XML fields & empty visual text never flag
    let mut cn_rep = validate_xml(XRECHNUNG_UBL_CREDITNOTE).expect("credit note");
    cn_rep.invoice.invoice_number = Some("42".to_string()); // len < 3 -> skipped
    cn_rep.invoice.vendor_ust_id = None;
    assert_eq!(cn_rep.invoice.total_vat_cents, 0);
    let cc_zero = klaracase_erechnung::crosscheck::crosscheck_xml_with_visual_text(
        &cn_rep.invoice,
        "Gutschrift 22.11.2026\nGesamtbetrag 500,00 EUR",
    );
    assert!(
        cc_zero.tamper_flags.is_empty(),
        "unexpected flags on 0-VAT/omitted fields: {:?}",
        cc_zero.tamper_flags
    );
    let cc_empty =
        klaracase_erechnung::crosscheck::crosscheck_xml_with_visual_text(&cn_rep.invoice, "   ");
    assert!(cc_empty.tamper_flags.is_empty());
}

#[test]
fn test_sample_xrechnung_ubl_xml() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/samples/xrechnung-ubl.xml");
    let xml_bytes = std::fs::read(path).expect("read xrechnung-ubl.xml");

    let rep = validate_xml(&xml_bytes).expect("validate XRechnung UBL sample");
    assert!(rep.ok);
    assert_eq!(rep.ampel, Ampel::Green);
    assert!(rep.errors.is_empty());
    assert!(rep.warnings.is_empty());
    assert!(rep.visual_warnings.is_empty());
    assert!(rep.tamper_flags.is_empty());
    assert_eq!(rep.invoice.erechnung_profile, "XRECHNUNG");
    assert_eq!(rep.invoice.erechnung_format, "xrechnung_ubl_invoice");
    assert_eq!(
        rep.invoice.buyer_reference.as_deref(),
        Some("04011000-12345-67")
    );
    assert_eq!(
        rep.invoice.vendor_iban.as_deref(),
        Some("DE89370400440532013000")
    );
    assert_eq!(rep.invoice.total_net_cents, 405_042);
    assert_eq!(rep.invoice.total_vat_cents, 76_958);
    assert_eq!(rep.invoice.total_gross_cents, 482_000);
}
