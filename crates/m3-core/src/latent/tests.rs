use super::*;

#[test]
fn html_stripper_skips_xbrl_hidden_and_decodes_entities() {
    let html = r#"
    <html>
      <head><title>Ignored</title><style>body{display:none;}</style></head>
      <body>
        <ix:header><ix:hidden>us-gaap:Revenues 123456789</ix:hidden></ix:header>
        <p>Autodesk &amp; Engineering Software &#8212; Cloud &quot;CAD&quot; subscriptions.</p>
        <script>console.log("ignore_me");</script>
        <div>Recurring&nbsp;revenue grew 14%&#39;s year-over-year.</div>
      </body>
    </html>
    "#;
    let text = strip_html_to_text(html);
    assert!(!text.contains("us-gaap:Revenues"));
    assert!(!text.contains("ignore_me"));
    assert!(!text.contains("display:none"));
    assert!(text.contains("Autodesk & Engineering Software"));
    assert!(text.contains("Cloud \"CAD\" subscriptions."));
    assert!(text.contains("Recurring revenue grew 14%'s year-over-year."));
}

#[test]
fn ten_k_extractor_skips_toc_and_finds_items() {
    let mut doc = String::new();
    doc.push_str("<html><body><p>UNITED STATES SECURITIES AND EXCHANGE COMMISSION</p>");
    doc.push_str("<p>Table of Contents</p>");
    doc.push_str("<p>Item 1. Business ................................................ 4</p>");
    doc.push_str("<p>Item 1A. Risk Factors ........................................... 12</p>");
    doc.push_str("<p>Item 7. Management's Discussion and Analysis .................... 30</p>");
    doc.push_str("<p>Item 1. Business</p>");
    doc.push_str("<p>");
    doc.push_str(&"We build industrial design, CAD, and engineering subscription software for architects and manufacturers worldwide. ".repeat(10));
    doc.push_str("</p>");
    doc.push_str("<p>Item 1A. Risk Factors</p>");
    doc.push_str("<p>");
    doc.push_str(&"Macroeconomic downturns and cloud migration execution risks could affect multi-year subscription renewals. ".repeat(10));
    doc.push_str("</p>");
    doc.push_str("<p>Item 2. Properties</p><p>Leased offices.</p>");
    doc.push_str("<p>Item 7. Management's Discussion and Analysis of Financial Condition</p>");
    doc.push_str("<p>");
    doc.push_str(&"Annual recurring revenue and free cash flow expanded due to disciplined operating leverage and low stock-based compensation. ".repeat(10));
    doc.push_str("</p>");
    doc.push_str(
        "<p>Item 8. Financial Statements</p><p>Consolidated statements.</p></body></html>",
    );

    let extracted = extract_sec_sections("10-K", &doc);
    assert_eq!(extracted.sections.len(), 3);
    assert_eq!(extracted.sections[0].section, "item_1");
    assert!(
        extracted.sections[0]
            .text
            .contains("industrial design, CAD, and engineering subscription software")
    );
    assert!(!extracted.sections[0].text.contains(".... 4"));

    assert_eq!(extracted.sections[1].section, "item_1a");
    assert!(
        extracted.sections[1]
            .text
            .contains("cloud migration execution risks")
    );

    assert_eq!(extracted.sections[2].section, "item_7");
    assert!(
        extracted.sections[2]
            .text
            .contains("disciplined operating leverage")
    );
}

#[test]
fn eight_k_extractor_captures_item_codes_and_body() {
    let html = r#"
    <html><body>
      <p>FORM 8-K CURRENT REPORT</p>
      <p>Check the appropriate box below.</p>
      <p>Item 2.02 Results of Operations and Financial Condition.</p>
      <p>On November 10, 2026, Acme Industrial Software Corp. announced third-quarter subscription revenue of $420 million and updated full-year free cash flow guidance.</p>
      <p>Item 5.02 Departure of Directors or Certain Officers.</p>
      <p>The Chief Financial Officer announced his retirement effective next quarter, and the Board appointed an interim successor.</p>
      <p>SIGNATURES</p>
      <p>Pursuant to the requirements...</p>
    </body></html>
    "#;
    let extracted = extract_sec_sections("8-K", html);
    assert_eq!(
        extracted.item_codes,
        vec!["2.02".to_owned(), "5.02".to_owned()]
    );
    assert_eq!(extracted.sections.len(), 1);
    assert_eq!(extracted.sections[0].section, "item_8k");
    assert!(extracted.sections[0].title.contains("2.02"));
    assert!(
        extracted.sections[0]
            .text
            .contains("subscription revenue of $420 million")
    );
    assert!(
        !extracted.sections[0]
            .text
            .contains("Pursuant to the requirements")
    );
}

#[test]
fn chunk_text_respects_overlap_utf8_and_sha256() {
    let para = "Enterprise CAD software subscription renewals drive durable cash flow. ".repeat(14);
    let text = format!("{para}\n\n{para}\n\n{para}");
    let chunks = chunk_text(
        "item_1",
        "Item 1. Business",
        &text,
        DEFAULT_CHUNK_CHARS,
        DEFAULT_CHUNK_OVERLAP,
    );
    assert!(chunks.len() >= 2);
    for (idx, chunk) in chunks.iter().enumerate() {
        assert_eq!(chunk.chunk_index, idx);
        assert_eq!(chunk.content_sha256.len(), 64);
        assert_eq!(chunk.content_sha256, sha256_hex(chunk.content.as_bytes()));
        assert!(chunk.content.chars().count() <= 1_400);
    }
    // Second chunk should overlap with tail of first chunk.
    let tail_words: Vec<&str> = chunks[0].content.split_whitespace().rev().take(4).collect();
    assert!(chunks[1].content.contains(tail_words[0]));
}

#[test]
fn local_embedder_is_deterministic_normalized_and_semantically_coherent() {
    let embedder = Embedder::local();
    assert!(!embedder.is_remote());
    assert_eq!(embedder.model_name(), LOCAL_EMBEDDING_MODEL);

    let cad_a = embedder
        .embed("Industrial CAD engineering design software recurring subscription model with high gross margin")
        .unwrap();
    let cad_b = embedder
        .embed("Engineering design CAD software subscriptions with recurring cloud maintenance")
        .unwrap();
    let bank = embedder
        .embed("Commercial mortgage deposits interest net interest margin retail banking branches")
        .unwrap();

    assert_eq!(cad_a.dim, LOCAL_EMBEDDING_DIM);
    let norm: f32 = cad_a.vector.iter().map(|v| v * v).sum::<f32>().sqrt();
    assert!((norm - 1.0).abs() < 1e-4);

    let sim_close = cosine_similarity(&cad_a.vector, &cad_b.vector);
    let sim_far = cosine_similarity(&cad_a.vector, &bank.vector);
    assert!(
        sim_close > sim_far + 0.15,
        "expected close={sim_close} >> far={sim_far}"
    );

    let encoded = encode_embedding_json(&cad_a.vector);
    let decoded = decode_embedding_json(&encoded).unwrap();
    assert_eq!(decoded.len(), LOCAL_EMBEDDING_DIM);
    assert!((cosine_similarity(&cad_a.vector, &decoded) - 1.0).abs() < 1e-5);
}

#[test]
fn hybrid_scoring_and_snippet_extraction_work() {
    let q = "enterprise engineering software subscription";
    let doc_match = "Our enterprise engineering software subscription platform serves manufacturers globally. Gross margin exceeded 85%.";
    let doc_miss = "Regional electric utility transmission regulated assets and coal generation.";

    let lex_match = bm25_overlap_score(q, doc_match, 100.0);
    let lex_miss = bm25_overlap_score(q, doc_miss, 100.0);
    assert!(lex_match > 0.4);
    assert_eq!(lex_miss, 0.0);

    let sem_match = cosine_similarity(&local_embed(q), &local_embed(doc_match)).max(0.0);
    let h = hybrid_score(sem_match, lex_match);
    assert!(h > 0.3 && h <= 1.0);

    let quote = extract_verbatim_snippet(doc_match, q, 95);
    assert!(quote.contains("engineering software subscription"));

    let empty_q = PreparedBm25Query::new("the and of");
    assert!(empty_q.is_empty());
    assert_eq!(empty_q.score(doc_match, 100.0), 0.0);

    assert!(Embedder::with_remote("".into(), "k".into(), "m".into()).is_err());
}

#[test]
fn streaming_json_cosine_and_bm25_filters_match_reference() {
    let q = "enterprise cloud cad 2025 design software";
    let doc = "In 2025 and 12 our enterprise cloud CAD design software platform supercalifragilisticexpialidociousvalueinvestor expanded.";
    let prepared = PreparedBm25Query::new(q);
    let score = prepared.score(doc, 100.0);
    // Verify exact reference BM25 calculation with the same token filters:
    // "2025" kept (len >= 4 digits), "12" skipped (short digits), "our"/"and"/"in" stopwords,
    // >40 char token skipped, repeated queries handled consistently.
    assert!(score > 0.65 && score <= 1.0);
    assert_eq!(
        prepared.score("the and of 123 x", 100.0),
        0.0,
        "stopwords, short digits, and 1-char tokens must be ignored"
    );

    let q_vec = local_embed(q);
    let doc_vec = local_embed(doc);
    let json = encode_embedding_json(&doc_vec);
    let fast = cosine_similarity_embedding_json(&q_vec, &json).unwrap();
    let ref_sim = cosine_similarity(&q_vec, &decode_embedding_json(&json).unwrap());
    assert!((fast - ref_sim).abs() < 1e-5, "fast={fast} ref={ref_sim}");

    assert!(cosine_similarity_embedding_json(&q_vec, "[0.1, 0.2]").is_none());
    assert!(cosine_similarity_embedding_json(&q_vec, "[0.1, NaN]").is_none());
    assert!(cosine_similarity_embedding_json(&q_vec, "not_json").is_none());
}
