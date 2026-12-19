// SPDX-License-Identifier: AGPL-3.0-or-later

import { inspectBpmnSource } from "@myoxus/bpmn-editor/source";
import { describe, expect, test } from "vitest";

import { remapBpmnTemplateIds } from "./remap-bpmn-ids";

const NCNAME_PATTERN = /^[A-Za-z_][A-Za-z0-9._-]*$/;

function collectDeclaredIds(xml: string): string[] {
  const ids: string[] = [];
  const tagPattern = /<(?![/!?])[^>]+>/g;
  const idAttrPattern = /\bid=(["'])([^"']+)\1/g;
  let tagMatch: RegExpExecArray | null;
  while ((tagMatch = tagPattern.exec(xml)) !== null) {
    const tag = tagMatch[0];
    idAttrPattern.lastIndex = 0;
    let attrMatch: RegExpExecArray | null;
    while ((attrMatch = idAttrPattern.exec(tag)) !== null) {
      ids.push(attrMatch[2]!);
    }
  }
  return ids;
}

const EDITABLE_BPMN_WITH_LANES_BOUNDARY_AND_DEFAULT_FLOW = `<?xml version="1.0" encoding="UTF-8"?>
<definitions id="Defs_1" targetNamespace="urn:myoxus:bpmn:test"
  xmlns="http://www.omg.org/spec/BPMN/20100524/MODEL"
  xmlns:bpmndi="http://www.omg.org/spec/BPMN/20100524/DI"
  xmlns:dc="http://www.omg.org/spec/DD/20100524/DC"
  xmlns:di="http://www.omg.org/spec/DD/20100524/DI">
  <!-- Keep comment reference Task_Triage untouched -->
  <message id="Msg_Alert" name="Alert Message" />
  <error id="Err_Timeout" name="Timeout Error" errorCode="TIMEOUT" />
  <escalation id="Esc_Tier2" name="Tier 2 Escalation" escalationCode="T2" />
  <signal id="Sig_Done" name="Completion Signal" />
  <itemDefinition id="Item_Ticket" />
  <dataStore id="Store_Tickets" name="Ticket Store" itemSubjectRef="Item_Ticket" />
  <process id="Process_1" name="Task_Triage Escalation Flow" isExecutable="false">
    <laneSet id="LaneSet_1">
      <lane id="Lane_Ops" name="Operations">
        <flowNodeRef>Start_1</flowNodeRef>
        <flowNodeRef>Task_Triage</flowNodeRef>
        <flowNodeRef>Boundary_SLA</flowNodeRef>
        <flowNodeRef>Gateway_Decision</flowNodeRef>
        <flowNodeRef>Task_Resolve</flowNodeRef>
        <flowNodeRef>Task_Escalate</flowNodeRef>
        <flowNodeRef>End_Done</flowNodeRef>
      </lane>
    </laneSet>
    <startEvent id="Start_1" name="Start_1 received">
      <outgoing>Flow_1</outgoing>
    </startEvent>
    <userTask id="Task_Triage" name="Triage Task_Triage">
      <documentation>Do not corrupt Task_Triage in documentation text.</documentation>
      <incoming>Flow_1</incoming>
      <outgoing>Flow_2</outgoing>
    </userTask>
    <boundaryEvent id="Boundary_SLA" name="SLA breach" attachedToRef="Task_Triage" cancelActivity="true">
      <outgoing>Flow_Esc</outgoing>
      <escalationEventDefinition id="EscDef_1" escalationRef="Esc_Tier2" />
    </boundaryEvent>
    <exclusiveGateway id="Gateway_Decision" name="Approved?" default="Flow_Resolve">
      <incoming>Flow_2</incoming>
      <outgoing>Flow_Resolve</outgoing>
      <outgoing>Flow_Reject</outgoing>
    </exclusiveGateway>
    <serviceTask id="Task_Resolve" name="Resolve">
      <incoming>Flow_Resolve</incoming>
      <outgoing>Flow_Finish</outgoing>
    </serviceTask>
    <userTask id="Task_Escalate" name="Escalate">
      <incoming>Flow_Esc</incoming>
      <incoming>Flow_Reject</incoming>
      <outgoing>Flow_EscFinish</outgoing>
    </userTask>
    <endEvent id="End_Done" name="Completed">
      <incoming>Flow_Finish</incoming>
      <incoming>Flow_EscFinish</incoming>
      <signalEventDefinition id="SigDef_1" signalRef="Sig_Done" />
    </endEvent>
    <dataStoreReference id="DataStoreRef_1" name="Tickets" dataStoreRef="Store_Tickets" />
    <sequenceFlow id="Flow_1" sourceRef="Start_1" targetRef="Task_Triage" />
    <sequenceFlow id="Flow_2" sourceRef="Task_Triage" targetRef="Gateway_Decision" />
    <sequenceFlow id="Flow_Resolve" name="Yes" sourceRef="Gateway_Decision" targetRef="Task_Resolve" />
    <sequenceFlow id="Flow_Reject" name="No" sourceRef="Gateway_Decision" targetRef="Task_Escalate" />
    <sequenceFlow id="Flow_Esc" sourceRef="Boundary_SLA" targetRef="Task_Escalate" />
    <sequenceFlow id="Flow_Finish" sourceRef="Task_Resolve" targetRef="End_Done" />
    <sequenceFlow id="Flow_EscFinish" sourceRef="Task_Escalate" targetRef="End_Done" />
  </process>
  <bpmndi:BPMNDiagram id="Diagram_1">
    <bpmndi:BPMNPlane id="Plane_1" bpmnElement="Process_1">
      <bpmndi:BPMNShape id="Shape_Lane_Ops" bpmnElement="Lane_Ops" isHorizontal="true">
        <dc:Bounds x="40" y="40" width="900" height="360" />
      </bpmndi:BPMNShape>
      <bpmndi:BPMNShape id="Shape_Start_1" bpmnElement="Start_1">
        <dc:Bounds x="100" y="140" width="36" height="36" />
      </bpmndi:BPMNShape>
      <bpmndi:BPMNShape id="Shape_Task_Triage" bpmnElement="Task_Triage">
        <dc:Bounds x="200" y="118" width="120" height="80" />
      </bpmndi:BPMNShape>
      <bpmndi:BPMNShape id="Shape_Boundary_SLA" bpmnElement="Boundary_SLA">
        <dc:Bounds x="242" y="180" width="36" height="36" />
      </bpmndi:BPMNShape>
      <bpmndi:BPMNShape id="Shape_Gateway_Decision" bpmnElement="Gateway_Decision" isMarkerVisible="true">
        <dc:Bounds x="380" y="133" width="50" height="50" />
      </bpmndi:BPMNShape>
      <bpmndi:BPMNShape id="Shape_Task_Resolve" bpmnElement="Task_Resolve">
        <dc:Bounds x="500" y="80" width="120" height="80" />
      </bpmndi:BPMNShape>
      <bpmndi:BPMNShape id="Shape_Task_Escalate" bpmnElement="Task_Escalate">
        <dc:Bounds x="500" y="220" width="120" height="80" />
      </bpmndi:BPMNShape>
      <bpmndi:BPMNShape id="Shape_End_Done" bpmnElement="End_Done">
        <dc:Bounds x="700" y="140" width="36" height="36" />
      </bpmndi:BPMNShape>
      <bpmndi:BPMNShape id="Shape_DataStoreRef_1" bpmnElement="DataStoreRef_1">
        <dc:Bounds x="200" y="280" width="50" height="50" />
      </bpmndi:BPMNShape>
      <bpmndi:BPMNEdge id="Edge_Flow_1" bpmnElement="Flow_1">
        <di:waypoint x="136" y="158" />
        <di:waypoint x="200" y="158" />
      </bpmndi:BPMNEdge>
      <bpmndi:BPMNEdge id="Edge_Flow_2" bpmnElement="Flow_2">
        <di:waypoint x="320" y="158" />
        <di:waypoint x="380" y="158" />
      </bpmndi:BPMNEdge>
      <bpmndi:BPMNEdge id="Edge_Flow_Resolve" bpmnElement="Flow_Resolve">
        <di:waypoint x="430" y="158" />
        <di:waypoint x="500" y="120" />
      </bpmndi:BPMNEdge>
      <bpmndi:BPMNEdge id="Edge_Flow_Reject" bpmnElement="Flow_Reject">
        <di:waypoint x="405" y="183" />
        <di:waypoint x="500" y="260" />
      </bpmndi:BPMNEdge>
      <bpmndi:BPMNEdge id="Edge_Flow_Esc" bpmnElement="Flow_Esc">
        <di:waypoint x="260" y="216" />
        <di:waypoint x="500" y="260" />
      </bpmndi:BPMNEdge>
      <bpmndi:BPMNEdge id="Edge_Flow_Finish" bpmnElement="Flow_Finish">
        <di:waypoint x="620" y="120" />
        <di:waypoint x="700" y="158" />
      </bpmndi:BPMNEdge>
      <bpmndi:BPMNEdge id="Edge_Flow_EscFinish" bpmnElement="Flow_EscFinish">
        <di:waypoint x="620" y="260" />
        <di:waypoint x="700" y="158" />
      </bpmndi:BPMNEdge>
    </bpmndi:BPMNPlane>
  </bpmndi:BPMNDiagram>
</definitions>
`;

describe("remapBpmnTemplateIds", () => {
  test("produces accepted editable BPMN 2.0 XML with zero shared IDs across runs and intact references", () => {
    const baseline = inspectBpmnSource(
      EDITABLE_BPMN_WITH_LANES_BOUNDARY_AND_DEFAULT_FLOW,
    );
    expect(baseline.status).toBe("accepted");

    const first = remapBpmnTemplateIds(
      EDITABLE_BPMN_WITH_LANES_BOUNDARY_AND_DEFAULT_FLOW,
    );
    const second = remapBpmnTemplateIds(
      EDITABLE_BPMN_WITH_LANES_BOUNDARY_AND_DEFAULT_FLOW,
    );

    const inspectedFirst = inspectBpmnSource(first);
    expect(inspectedFirst.status).toBe("accepted");
    if (inspectedFirst.status === "accepted") {
      expect(inspectedFirst.editability.state).toBe("editable");
    }

    const inspectedSecond = inspectBpmnSource(second);
    expect(inspectedSecond.status).toBe("accepted");
    if (inspectedSecond.status === "accepted") {
      expect(inspectedSecond.editability.state).toBe("editable");
    }

    const originalIds = new Set(
      collectDeclaredIds(EDITABLE_BPMN_WITH_LANES_BOUNDARY_AND_DEFAULT_FLOW),
    );
    const firstIds = collectDeclaredIds(first);
    const secondIds = collectDeclaredIds(second);

    expect(firstIds.length).toBe(originalIds.size);
    expect(secondIds.length).toBe(originalIds.size);
    expect(new Set(firstIds).size).toBe(firstIds.length);
    expect(new Set(secondIds).size).toBe(secondIds.length);

    for (const id of firstIds) {
      expect(id).toMatch(NCNAME_PATTERN);
      expect(originalIds.has(id)).toBe(false);
    }
    const firstIdSet = new Set(firstIds);
    for (const id of secondIds) {
      expect(id).toMatch(NCNAME_PATTERN);
      expect(originalIds.has(id)).toBe(false);
      expect(firstIdSet.has(id)).toBe(false);
    }

    // Labels, documentation text, and XML comments remain uncorrupted.
    expect(first).toContain('name="Task_Triage Escalation Flow"');
    expect(first).toContain('name="Start_1 received"');
    expect(first).toContain('name="Triage Task_Triage"');
    expect(first).toContain(
      "<documentation>Do not corrupt Task_Triage in documentation text.</documentation>",
    );
    expect(first).toContain(
      "<!-- Keep comment reference Task_Triage untouched -->",
    );

    // Reference attributes and text elements all resolve to newly generated IDs.
    for (const refMatch of first.matchAll(
      /\b(?:bpmnElement|sourceRef|targetRef|attachedToRef|default|dataStoreRef|itemSubjectRef|escalationRef|signalRef)="([^"]+)"/g,
    )) {
      expect(firstIdSet.has(refMatch[1]!)).toBe(true);
    }
    for (const textRefMatch of first.matchAll(
      /<(?:flowNodeRef|incoming|outgoing)>([^<]+)<\/(?:flowNodeRef|incoming|outgoing)>/g,
    )) {
      expect(firstIdSet.has(textRefMatch[1]!.trim())).toBe(true);
    }
  });

  test("remaps processRef, messageRef, errorRef, data association sourceRef/targetRef elements, and local QNames without touching foreign QNames", () => {
    const xml = `<?xml version="1.0" encoding="UTF-8"?>
<b:definitions id="Def_Collab" targetNamespace="urn:local:ns"
  xmlns:b="http://www.omg.org/spec/BPMN/20100524/MODEL"
  xmlns:tns="urn:local:ns"
  xmlns:foreign="urn:external:ns">
  <b:message id="Msg_Local" name="Local" />
  <b:error id="Err_Local" name="Error" />
  <b:collaboration id="Collab_1">
    <b:participant id="Part_1" name="Pool" processRef="Proc_1" />
  </b:collaboration>
  <b:process id="Proc_1">
    <b:laneSet id="LS_1">
      <b:lane id="Lane_1">
        <b:flowNodeRef>Task_A</b:flowNodeRef>
      </b:lane>
    </b:laneSet>
    <b:startEvent id="Start_Msg">
      <b:messageEventDefinition id="MsgDef_1" messageRef="tns:Msg_Local" />
    </b:startEvent>
    <b:serviceTask id="Task_A">
      <b:dataInputAssociation id="DIA_1">
        <b:sourceRef>DataObj_1</b:sourceRef>
        <b:targetRef>Input_1</b:targetRef>
      </b:dataInputAssociation>
    </b:serviceTask>
    <b:dataObjectReference id="DataObj_1" />
    <b:dataInput id="Input_1" />
    <b:endEvent id="End_Err">
      <b:errorEventDefinition id="ErrDef_1" errorRef="Err_Local" />
    </b:endEvent>
    <b:operation id="Op_1">
      <b:inMessageRef>tns:Msg_Local</b:inMessageRef>
      <b:outMessageRef>foreign:Msg_Local</b:outMessageRef>
    </b:operation>
  </b:process>
</b:definitions>`;

    const remapped = remapBpmnTemplateIds(xml);
    const ids = new Set(collectDeclaredIds(remapped));

    // processRef, local QName messageRef, errorRef, and element refs all remapped
    const processRef = /processRef="([^"]+)"/.exec(remapped)?.[1];
    expect(processRef).toBeDefined();
    expect(ids.has(processRef!)).toBe(true);
    expect(processRef).not.toBe("Proc_1");

    const msgRef = /messageRef="([^"]+)"/.exec(remapped)?.[1];
    expect(msgRef).toMatch(/^tns:/);
    expect(ids.has(msgRef!.slice(4))).toBe(true);

    const errRef = /errorRef="([^"]+)"/.exec(remapped)?.[1];
    expect(errRef).toBeDefined();
    expect(ids.has(errRef!)).toBe(true);

    const flowNodeRef = /<b:flowNodeRef>([^<]+)<\/b:flowNodeRef>/.exec(
      remapped,
    )?.[1];
    expect(flowNodeRef).toBeDefined();
    expect(ids.has(flowNodeRef!)).toBe(true);

    const sourceRefText = /<b:sourceRef>([^<]+)<\/b:sourceRef>/.exec(
      remapped,
    )?.[1];
    const targetRefText = /<b:targetRef>([^<]+)<\/b:targetRef>/.exec(
      remapped,
    )?.[1];
    expect(ids.has(sourceRefText!)).toBe(true);
    expect(ids.has(targetRefText!)).toBe(true);

    // Local tns: inMessageRef remapped, foreign: outMessageRef preserved verbatim
    const inMsg = /<b:inMessageRef>([^<]+)<\/b:inMessageRef>/.exec(
      remapped,
    )?.[1];
    expect(inMsg).toBe(msgRef);
    expect(remapped).toContain(
      "<b:outMessageRef>foreign:Msg_Local</b:outMessageRef>",
    );
  });

  test("remaps tns-prefixed flow/boundary/default refs, eventDefinitionRef, resourceRef, labelStyle, and scoped refs while preserving non-identity QNames", () => {
    const xml = `<?xml version="1.0" encoding="UTF-8"?>
<b:definitions id="Def_Ext" targetNamespace="urn:local:ns"
  xmlns:b="http://www.omg.org/spec/BPMN/20100524/MODEL"
  xmlns:bpmndi="http://www.omg.org/spec/BPMN/20100524/DI"
  xmlns:dc="http://www.omg.org/spec/DD/20100524/DC"
  xmlns:tns="urn:local:ns">
  <b:itemDefinition id="OrderType" structureRef="tns:OrderType" />
  <b:itemDefinition id="Item_Err" structureRef="OrderType" />
  <b:error id="Err_Order" name="Order Error" structureRef="tns:Item_Err" />
  <b:correlationProperty id="CorrProp_1" name="OrderCorrelation" type="tns:Item_Err" />
  <b:interface id="OrderService" name="Order Service" implementationRef="tns:OrderService">
    <b:operation id="Op_Submit" name="Submit" implementationRef="tns:Op_Submit">
      <b:inMessageRef>tns:Msg_In</b:inMessageRef>
    </b:operation>
  </b:interface>
  <b:message id="Msg_In" name="Inbound" />
  <b:resource id="Res_Reviewer" name="Reviewer">
    <b:resourceParameter id="Param_Owner" name="owner" type="tns:OrderType" />
  </b:resource>
  <b:signalEventDefinition id="SharedSigDef_1" />
  <b:process id="Proc_Main">
    <b:startEvent id="Start_A">
      <b:eventDefinitionRef>tns:SharedSigDef_1</b:eventDefinitionRef>
    </b:startEvent>
    <b:userTask id="Task_Review">
      <b:potentialOwner id="Owner_1">
        <b:resourceRef>tns:Res_Reviewer</b:resourceRef>
      </b:potentialOwner>
      <b:multiInstanceLoopCharacteristics id="Loop_1">
        <b:loopDataInputRef>tns:DataIn_1</b:loopDataInputRef>
        <b:loopDataOutputRef>tns:DataOut_1</b:loopDataOutputRef>
      </b:multiInstanceLoopCharacteristics>
    </b:userTask>
    <b:dataInput id="DataIn_1" />
    <b:dataOutput id="DataOut_1" />
    <b:boundaryEvent id="Bound_1" attachedToRef="tns:Task_Review">
      <b:compensateEventDefinition id="Comp_1" activityRef="tns:Task_Review" />
    </b:boundaryEvent>
    <b:intermediateThrowEvent id="LinkThrow_1">
      <b:linkEventDefinition id="LinkDef_Throw" name="next">
        <b:target>tns:LinkDef_Catch</b:target>
      </b:linkEventDefinition>
    </b:intermediateThrowEvent>
    <b:intermediateCatchEvent id="LinkCatch_1">
      <b:linkEventDefinition id="LinkDef_Catch" name="next">
        <b:source>tns:LinkDef_Throw</b:source>
      </b:linkEventDefinition>
    </b:intermediateCatchEvent>
    <b:exclusiveGateway id="Gw_1" default="tns:Flow_Default" />
    <b:sequenceFlow id="Flow_Default" sourceRef="tns:Gw_1" targetRef="tns:Task_Review" />
    <b:extensionElements>
      <custom:meta xmlns:custom="urn:custom:meta"><custom:source>tns:LinkDef_Throw</custom:source></custom:meta>
    </b:extensionElements>
  </b:process>
  <bpmndi:BPMNDiagram id="Diag_Ext">
    <bpmndi:BPMNPlane id="Plane_Ext" bpmnElement="tns:Proc_Main">
      <bpmndi:BPMNShape id="Shape_Task" bpmnElement="tns:Task_Review">
        <dc:Bounds x="100" y="100" width="120" height="80" />
        <bpmndi:BPMNLabel id="Label_Task" labelStyle="tns:Style_1" />
      </bpmndi:BPMNShape>
    </bpmndi:BPMNPlane>
    <bpmndi:BPMNLabelStyle id="Style_1">
      <dc:Font name="Inter" size="12" />
    </bpmndi:BPMNLabelStyle>
  </bpmndi:BPMNDiagram>
</b:definitions>`;

    const remapped = remapBpmnTemplateIds(xml);
    const ids = new Set(collectDeclaredIds(remapped));

    // tns-prefixed sourceRef, targetRef, attachedToRef, activityRef, default, labelStyle, resourceParameter/@type
    for (const attrName of [
      "sourceRef",
      "targetRef",
      "attachedToRef",
      "activityRef",
      "default",
      "labelStyle",
      "type",
    ]) {
      const value = new RegExp(`\\b${attrName}="([^"]+)"`).exec(remapped)?.[1];
      expect(value, `expected ${attrName} to be remapped`).toMatch(/^tns:/);
      expect(
        ids.has(value!.slice(4)),
        `expected ${attrName} target in ids`,
      ).toBe(true);
    }

    // error/@structureRef and correlationProperty/@type point to Item_Err and MUST remap
    const errorStructRef = /<b:error\b[^>]*\bstructureRef="([^"]+)"/.exec(
      remapped,
    )?.[1];
    expect(errorStructRef).toMatch(/^tns:/);
    expect(ids.has(errorStructRef!.slice(4))).toBe(true);
    const corrPropType = /<b:correlationProperty\b[^>]*\btype="([^"]+)"/.exec(
      remapped,
    )?.[1];
    expect(corrPropType).toBe(errorStructRef);

    // Text elements: eventDefinitionRef, resourceRef, loopDataInputRef/OutputRef, linkEventDefinition source/target
    for (const tag of [
      "eventDefinitionRef",
      "resourceRef",
      "loopDataInputRef",
      "loopDataOutputRef",
      "source",
      "target",
    ]) {
      const value = new RegExp(`<b:${tag}>([^<]+)</b:${tag}>`).exec(
        remapped,
      )?.[1];
      expect(value, `expected <b:${tag}> to be remapped`).toMatch(/^tns:/);
      expect(
        ids.has(value!.slice(4)),
        `expected <b:${tag}> target in ids`,
      ).toBe(true);
    }

    // Non-link/relationship <custom:source> is NOT rewritten
    expect(remapped).toContain(
      "<custom:source>tns:LinkDef_Throw</custom:source>",
    );

    // Non-identity QNames MUST be preserved verbatim even when matching a declared ID
    expect(remapped).toMatch(
      /<b:itemDefinition\b[^>]*\bstructureRef="tns:OrderType"/,
    );
    expect(remapped).toMatch(
      /<b:itemDefinition\b[^>]*\bstructureRef="OrderType"/,
    );
    expect(remapped).toMatch(
      /<b:interface\b[^>]*\bimplementationRef="tns:OrderService"/,
    );
    expect(remapped).toMatch(
      /<b:operation\b[^>]*\bimplementationRef="tns:Op_Submit"/,
    );
  });
});
